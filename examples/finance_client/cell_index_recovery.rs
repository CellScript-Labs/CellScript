//! Restart a complete read-only index from checkpoints written by this application.

use super::cell_index::{BlockRef, CellIndex, Hash, IndexError, SyncError};
use anyhow::{anyhow, ensure, Context, Result};
use cellscript::ckb_blake2b256;
use ckb_sdk::rpc::CkbRpcClient;
use ckb_types::{
    core::{BlockView, HeaderView},
    packed,
    prelude::*,
    H256,
};
use ring::{
    hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

pub(super) const RETAINED: usize = 8;
const DIRECTORY_LIMIT: usize = 128;

pub struct CheckpointStore {
    root: PathBuf,
    key: hmac::Key,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Recovery {
    pub selected: BlockRef,
    pub resumed_from: Option<BlockRef>,
    pub fetched_blocks: usize,
    pub rejected_checkpoints: usize,
    pub unavailable_ancestors: usize,
    pub checkpoint_written: bool,
}

impl CheckpointStore {
    /// The application owns the key location, outside the cache root. Only
    /// the index writer and its restart processes may read or replace that key.
    pub fn open(root: &Path, key_path: &Path) -> Result<Self> {
        Ok(Self { root: root.into(), key: load_writer_key(key_path)? })
    }

    /// Reconcile the selected chain before returning or saving any cached data.
    pub fn sync_node_tip(&self, scope: CellIndex, client: &CkbRpcClient, fetch_limit: usize) -> Result<(CellIndex, Recovery)> {
        let genesis = client.get_block_hash(0u64.into())?.context("index node has no genesis")?;
        ensure!(genesis.as_bytes() == scope.genesis(), "index node genesis differs from cache scope");
        let selected = checked_tip(client)?;
        let (index, mut recovery) = self.recover_to(scope, selected, fetch_limit, |hash| {
            client
                .get_packed_block(H256::from(hash))?
                .map(|bytes| {
                    // Keep the node header when calculating the exact body hashes.
                    packed::Block::from_compatible_slice(bytes.as_bytes())
                        .map(IntoBlockView::into_view_without_reset_header)
                        .context("decode packed Cell index block")
                })
                .transpose()
        })?;
        ensure!(checked_tip(client)? == selected, "node tip moved during Cell index recovery");
        if recovery.resumed_from != Some(selected) {
            recovery.checkpoint_written = self.persist(&index).is_ok();
        }
        Ok((index, recovery))
    }

    // The caller selects and rechecks the canonical tip. No snapshot is
    // written until that recheck passes.
    pub(super) fn recover_to(
        &self,
        scope: CellIndex,
        selected: BlockRef,
        fetch_limit: usize,
        mut fetch: impl FnMut(Hash) -> Result<Option<BlockView>>,
    ) -> Result<(CellIndex, Recovery)> {
        ensure!(scope.tip().is_none(), "Cell index recovery needs a fresh scope");
        let mut recovery = Recovery {
            selected,
            resumed_from: None,
            fetched_blocks: 0,
            rejected_checkpoints: 0,
            unavailable_ancestors: 0,
            checkpoint_written: false,
        };
        let mut counted_fetch = |hash| {
            recovery.fetched_blocks += 1;
            fetch(hash)
        };
        let directory = self.directory(&scope)?;
        let paths = match candidates(&directory) {
            Ok(paths) => paths,
            Err(_) => {
                recovery.rejected_checkpoints += 1;
                Vec::new()
            }
        };
        for path in paths.into_iter().rev().take(RETAINED) {
            let Some((mut index, previous)) = scope.open_sealed_checkpoint(&path, &self.key).ok().and_then(|index| {
                let tip = index.tip()?;
                (path.file_name()? == file_name(tip).as_str()).then_some((index, tip))
            }) else {
                recovery.rejected_checkpoints += 1;
                continue;
            };
            match index.sync_to(selected, fetch_limit, &mut counted_fetch) {
                Ok(()) => {
                    recovery.resumed_from = Some(previous);
                    return Ok((index, recovery));
                }
                Err(SyncError::Index(IndexError::UnknownAncestor) | SyncError::FetchLimit) => recovery.unavailable_ancestors += 1,
                Err(error) => return Err(anyhow!("index checkpoint replay: {error:?}")),
            }
        }
        let mut index = scope;
        index.sync_to(selected, fetch_limit, counted_fetch).map_err(|error| anyhow!("index clean replay: {error:?}"))?;
        Ok((index, recovery))
    }

    pub(super) fn persist(&self, index: &CellIndex) -> Result<()> {
        let tip = index.tip().context("cannot store a Cell index without a tip")?;
        let path = self.checkpoint_path(index, tip)?;
        let directory = path.parent().context("missing Cell index checkpoint directory")?;
        fs::create_dir_all(directory)?;
        index.seal_checkpoint(&path, &self.key)?;
        prune(directory, &path)
    }

    pub(super) fn checkpoint_path(&self, scope: &CellIndex, block: BlockRef) -> Result<PathBuf> {
        Ok(self.directory(scope)?.join(file_name(block)))
    }

    /// Read the record persisted by a completed synchronization that already
    /// selected this exact block. Ordinary discovery uses `sync_node_tip`.
    pub(super) fn read_saved(&self, scope: &CellIndex, block: BlockRef) -> Result<CellIndex> {
        let index = scope.open_sealed_checkpoint(&self.checkpoint_path(scope, block)?, &self.key)?;
        ensure!(index.tip() == Some(block), "checkpoint file does not match its declared tip");
        Ok(index)
    }

    fn directory(&self, scope: &CellIndex) -> Result<PathBuf> {
        let identity = serde_json::to_vec(&("cellscript-sealed-cell-index-v1", scope.genesis, &scope.filters, scope.max_depth))?;
        Ok(self.root.join(hex::encode(ckb_blake2b256(&identity))))
    }
}

fn checked_tip(client: &CkbRpcClient) -> Result<BlockRef> {
    let json = client.get_tip_header()?;
    let claimed: Hash = json.hash.clone().into();
    let header: HeaderView = json.into();
    let hash: Hash = header.hash().unpack();
    ensure!(hash == claimed, "Cell index node reported a mismatched tip hash");
    Ok(BlockRef { hash, height: header.number() })
}

pub(super) fn prune(directory: &Path, path: &Path) -> Result<()> {
    let paths = candidates(directory)?;
    // Keep the checkpoint just written, including a lower tip after a reorg.
    for old in paths.into_iter().rev().filter(|old| old != path).skip(RETAINED - 1) {
        match fs::remove_file(old) {
            Ok(()) => {}
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn file_name(tip: BlockRef) -> String {
    format!("{:020}-{}.checkpoint", tip.height, hex::encode(tip.hash))
}

pub(super) fn candidates(directory: &Path) -> Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    let mut paths = Vec::new();
    for (index, entry) in entries.enumerate() {
        ensure!(index < DIRECTORY_LIMIT, "Cell index cache directory entry limit");
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        if let Some((height, hash)) =
            name.to_str().and_then(|name| name.strip_suffix(".checkpoint")).and_then(|name| name.split_once('-'))
            && height.len() == 20
            && height.parse::<u64>().is_ok()
            && hash.len() == 64
            && hash.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            paths.push(entry.path());
        }
    }
    paths.sort_unstable();
    Ok(paths)
}

pub(super) fn load_writer_key(key_path: &Path) -> Result<hmac::Key> {
    let mut key = [0; 32];
    if !read_key(key_path, &mut key)? {
        SystemRandom::new().fill(&mut key).map_err(|_| anyhow!("generate Cell index checkpoint key"))?;
        let parent = key_path.parent().filter(|path| !path.as_os_str().is_empty()).unwrap_or(Path::new("."));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        file.write_all(&key)?;
        file.as_file().sync_all()?;
        match file.persist_noclobber(key_path) {
            Ok(_) => {
                #[cfg(unix)]
                File::open(parent)?.sync_all()?;
            }
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                ensure!(read_key(key_path, &mut key)?, "Cell index key disappeared during creation");
            }
            Err(error) => return Err(error).context("persist Cell index checkpoint key"),
        }
    }
    Ok(hmac::Key::new(hmac::HMAC_SHA256, &key))
}

fn read_key(path: &Path, key: &mut [u8; 32]) -> Result<bool> {
    let metadata = match path.symlink_metadata() {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    ensure!(metadata.is_file(), "Cell index key must be a regular file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        ensure!(metadata.permissions().mode() & 0o077 == 0, "Cell index key must be private to the application");
    }
    let mut file = File::open(path)?;
    file.read_exact(key)?;
    ensure!(file.read(&mut [0])? == 0, "Cell index key has the wrong length");
    Ok(true)
}
