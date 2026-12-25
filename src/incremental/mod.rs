use crate::error::{CompileError, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The largest cache file read: a cache is this compiler's own JSON.
const MAX_CACHE_FILE_BYTES: usize = 64 * 1024 * 1024;

pub struct IncrementalCompiler {
    cache_dir: PathBuf,
    dep_graph: DependencyGraph,
    _file_hashes: HashMap<PathBuf, u64>,
    unit_cache: HashMap<String, CompiledUnit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CompiledUnit {
    pub source_path: PathBuf,
    pub source_hash: FileDigest,
    pub compiler_version: String,
    pub compilation_policy: String,
    pub output_path: PathBuf,
    /// The output as it stood when the unit was recorded. `None` when no
    /// output existed yet: one written later was never checked against.
    pub output_hash: Option<FileDigest>,
    pub dependencies: Vec<PathBuf>,
    pub timestamp: SystemTime,
    pub compile_options: CompileOptions,
}

/// A file's bytes under SHA-256, framed by domain and length. Two files
/// share a digest only when they share their bytes, and no platform or
/// compiler build reads a digest differently from another.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileDigest(#[serde(with = "digest_hex")] [u8; 32]);

mod digest_hex {
    pub fn serialize<S: serde::Serializer>(digest: &[u8; 32], serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&hex::encode(digest))
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<[u8; 32], D::Error> {
        let text: String = serde::Deserialize::deserialize(deserializer)?;
        hex::decode(text.trim_start_matches("0x"))
            .ok()
            .and_then(|bytes| bytes.try_into().ok())
            .ok_or_else(|| serde::de::Error::custom("a file digest is 32 bytes in hex"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Hash, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CompileOptions {
    pub target: String,
    pub debug: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DependencyGraph {
    pub dependents: HashMap<PathBuf, HashSet<PathBuf>>,
    pub dependencies: HashMap<PathBuf, HashSet<PathBuf>>,
}

pub struct ChangeDetector {
    snapshots: HashMap<PathBuf, FileSnapshot>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileSnapshot {
    pub path: PathBuf,
    pub hash: FileDigest,
    pub mtime: SystemTime,
    pub size: u64,
}

impl IncrementalCompiler {
    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        let cache_dir = cache_dir.as_ref().to_path_buf();

        fs::create_dir_all(&cache_dir).ok();

        Self { cache_dir, dep_graph: DependencyGraph::default(), _file_hashes: HashMap::new(), unit_cache: HashMap::new() }
    }

    pub fn load_cache(&mut self) -> Result<()> {
        let cache_file = self.cache_dir.join("compile_cache.json");

        if cache_file.exists() {
            let content = read_cache_file(&cache_file)?;
            let cache: IncrementalCache = serde_json::from_str(&content)?;
            self.dep_graph = cache.dep_graph;
            self.unit_cache = cache.units;
        }

        Ok(())
    }

    pub fn save_cache(&self) -> Result<()> {
        let cache_file = self.cache_dir.join("compile_cache.json");

        let cache = IncrementalCache { dep_graph: self.dep_graph.clone(), units: self.unit_cache.clone() };

        let content = serde_json::to_string_pretty(&cache)?;
        // A link holding the cache's name would carry the write to its target.
        if fs::symlink_metadata(&cache_file).is_ok_and(|metadata| metadata.file_type().is_symlink()) {
            return Err(CompileError::without_span(format!(
                "incremental cache '{}' is a symbolic link: writing through it would overwrite its target",
                cache_file.display()
            )));
        }
        fs::write(&cache_file, content)?;

        Ok(())
    }

    pub fn needs_recompile(&self, source: &Path, options: &CompileOptions) -> bool {
        let source_str = source.to_string_lossy().to_string();

        let Some(unit) = self.unit_cache.get(&source_str) else {
            return true;
        };

        if unit.compiler_version != crate::VERSION
            || unit.compilation_policy != crate::COMPILATION_POLICY
            || unit.compile_options != *options
        {
            return true;
        }

        let current_hash = match compute_file_hash(source) {
            Ok(h) => h,
            Err(_) => return true,
        };

        if unit.source_hash != current_hash {
            return true;
        }

        // An output recorded with the unit is part of what keeps it
        // current: replaced or gone, the unit is rebuilt.
        if unit.output_hash.is_some_and(|recorded| !matches!(compute_file_hash(&unit.output_path), Ok(digest) if digest == recorded)) {
            return true;
        }

        for dep in &unit.dependencies {
            let dep_hash = match compute_file_hash(dep) {
                Ok(h) => h,
                Err(_) => return true,
            };

            let dep_str = dep.to_string_lossy().to_string();
            if let Some(dep_unit) = self.unit_cache.get(&dep_str) {
                if dep_unit.source_hash != dep_hash {
                    return true;
                }
            } else {
                return true;
            }
        }

        false
    }

    pub fn get_affected_files(&self, changed_file: &Path) -> HashSet<PathBuf> {
        let mut affected = HashSet::new();
        let mut to_process = vec![changed_file.to_path_buf()];

        while let Some(file) = to_process.pop() {
            if let Some(dependents) = self.dep_graph.dependents.get(&file) {
                for dependent in dependents {
                    if affected.insert(dependent.clone()) {
                        to_process.push(dependent.clone());
                    }
                }
            }
        }

        affected
    }

    pub fn record_compilation(
        &mut self,
        source: &Path,
        output: &Path,
        dependencies: Vec<PathBuf>,
        options: &CompileOptions,
    ) -> Result<()> {
        let source_hash = compute_file_hash(source)?;
        let output_hash = compute_file_hash(output).ok();

        let unit = CompiledUnit {
            compiler_version: crate::VERSION.into(),
            compilation_policy: crate::COMPILATION_POLICY.into(),
            source_path: source.to_path_buf(),
            source_hash,
            output_path: output.to_path_buf(),
            output_hash,
            dependencies: dependencies.clone(),
            timestamp: SystemTime::now(),
            compile_options: options.clone(),
        };

        for dep in &dependencies {
            self.dep_graph.dependents.entry(dep.clone()).or_default().insert(source.to_path_buf());
        }

        self.dep_graph.dependencies.entry(source.to_path_buf()).or_default().extend(dependencies);

        let source_str = source.to_string_lossy().to_string();
        self.unit_cache.insert(source_str, unit);

        Ok(())
    }

    pub fn clean_cache(&mut self, max_age_days: u64) -> Result<usize> {
        let now = SystemTime::now();
        // An age past what a duration holds expires nothing early.
        let max_age = Duration::from_secs(max_age_days.saturating_mul(24 * 60 * 60));

        let to_remove: Vec<String> = self
            .unit_cache
            .iter()
            .filter(|(_, unit)| now.duration_since(unit.timestamp).unwrap_or(max_age) > max_age)
            .map(|(k, _)| k.clone())
            .collect();

        let count = to_remove.len();
        for key in to_remove {
            if let Some(unit) = self.unit_cache.remove(&key) {
                self.remove_cached_output(&unit.output_path);
            }
        }

        Ok(count)
    }

    /// Deletes an output only where this cache keeps outputs: a regular
    /// file of its own directory, reached through no link. A record naming
    /// another file is dropped and the file stays.
    fn remove_cached_output(&self, output: &Path) -> bool {
        let directory = self.cache_dir.canonicalize().ok();
        let parent = output.parent().and_then(|parent| parent.canonicalize().ok());
        let (Some(directory), Some(parent)) = (directory, parent) else {
            return false;
        };
        if !parent.starts_with(&directory) || !fs::symlink_metadata(output).is_ok_and(|metadata| metadata.is_file()) {
            return false;
        }
        fs::remove_file(output).is_ok()
    }

    pub fn get_stats(&self) -> CacheStats {
        CacheStats {
            total_units: self.unit_cache.len(),
            total_size: self.unit_cache.values().map(|u| u.output_path.metadata().map(|m| m.len()).unwrap_or(0)).sum(),
        }
    }

    pub fn invalidate(&mut self, path: &Path) {
        let path_str = path.to_string_lossy().to_string();
        self.unit_cache.remove(&path_str);

        let affected = self.get_affected_files(path);
        for file in affected {
            let file_str = file.to_string_lossy().to_string();
            self.unit_cache.remove(&file_str);
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct IncrementalCache {
    pub dep_graph: DependencyGraph,
    pub units: HashMap<String, CompiledUnit>,
}

#[derive(Debug, Clone)]
pub struct CacheStats {
    pub total_units: usize,
    pub total_size: u64,
}

impl Default for ChangeDetector {
    fn default() -> Self {
        Self::new()
    }
}

impl ChangeDetector {
    pub fn new() -> Self {
        Self { snapshots: HashMap::new() }
    }

    pub fn snapshot(&mut self, path: &Path) -> Result<()> {
        let metadata = fs::metadata(path)?;
        let hash = compute_file_hash(path)?;

        let snapshot = FileSnapshot { path: path.to_path_buf(), hash, mtime: metadata.modified()?, size: metadata.len() };

        self.snapshots.insert(path.to_path_buf(), snapshot);
        Ok(())
    }

    pub fn has_changed(&self, path: &Path) -> bool {
        let Some(snapshot) = self.snapshots.get(path) else {
            return true;
        };

        let Ok(metadata) = fs::metadata(path) else {
            return true;
        };

        if metadata.len() != snapshot.size {
            return true;
        }

        if let Ok(mtime) = metadata.modified()
            && mtime != snapshot.mtime
        {
            let Ok(hash) = compute_file_hash(path) else {
                return true;
            };
            return hash != snapshot.hash;
        }

        false
    }

    pub fn get_changed_files(&self) -> Vec<PathBuf> {
        self.snapshots.keys().filter(|p| self.has_changed(p)).cloned().collect()
    }
}

fn compute_file_hash(path: &Path) -> Result<FileDigest> {
    let content = fs::read(path)?;
    Ok(FileDigest::of(&content))
}

impl FileDigest {
    fn of(content: &[u8]) -> Self {
        let mut hasher = Sha256::new();
        hasher.update(b"cellscript-incremental-file-v1\0");
        hasher.update((content.len() as u64).to_le_bytes());
        hasher.update(content);
        FileDigest(hasher.finalize().into())
    }
}

/// The cache file is this compiler's own JSON: it is read under a cap.
fn read_cache_file(cache_file: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    File::open(cache_file)?.take(MAX_CACHE_FILE_BYTES as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CACHE_FILE_BYTES {
        return Err(CompileError::without_span(format!(
            "incremental cache '{}' exceeds {MAX_CACHE_FILE_BYTES} bytes",
            cache_file.display()
        )));
    }
    String::from_utf8(bytes).map_err(|error| {
        CompileError::without_span(format!("incremental cache '{}' is not valid UTF-8: {error}", cache_file.display()))
    })
}

pub struct ParallelCompiler {
    compiler: IncrementalCompiler,
    _parallelism: usize,
}

impl ParallelCompiler {
    pub fn new(cache_dir: impl AsRef<Path>, parallelism: usize) -> Self {
        Self { compiler: IncrementalCompiler::new(cache_dir), _parallelism: parallelism }
    }

    pub fn compile_batch(&mut self, files: &[PathBuf], options: &CompileOptions) -> Vec<CompileResult> {
        let to_compile: Vec<_> = files.iter().filter(|f| self.compiler.needs_recompile(f, options)).cloned().collect();

        let sorted = self.topological_sort(&to_compile);

        let mut results = Vec::new();
        for file in sorted {
            results.push(CompileResult { source: file, success: true, output: None, error: None });
        }

        results
    }

    fn topological_sort(&self, files: &[PathBuf]) -> Vec<PathBuf> {
        let selected = files.iter().cloned().collect::<HashSet<_>>();
        let original_index = files.iter().enumerate().map(|(index, file)| (file.clone(), index)).collect::<HashMap<_, _>>();
        let mut indegree = files.iter().cloned().map(|file| (file, 0usize)).collect::<HashMap<_, _>>();
        let mut dependents = HashMap::<PathBuf, Vec<PathBuf>>::new();

        for file in files {
            let Some(dependencies) = self.compiler.dep_graph.dependencies.get(file) else {
                continue;
            };
            for dependency in dependencies {
                if selected.contains(dependency) {
                    *indegree.entry(file.clone()).or_default() += 1;
                    dependents.entry(dependency.clone()).or_default().push(file.clone());
                }
            }
        }

        let mut ready = files.iter().filter(|file| indegree.get(*file).copied().unwrap_or_default() == 0).cloned().collect::<Vec<_>>();
        ready.sort_by_key(|file| original_index.get(file).copied().unwrap_or(usize::MAX));
        ready.reverse();

        let mut sorted = Vec::with_capacity(files.len());
        while let Some(file) = ready.pop() {
            sorted.push(file.clone());
            let Some(children) = dependents.get(&file) else {
                continue;
            };
            for dependent in children {
                let Some(count) = indegree.get_mut(dependent) else {
                    continue;
                };
                *count = count.saturating_sub(1);
                if *count == 0 {
                    ready.push(dependent.clone());
                }
            }
            ready.sort_by_key(|file| original_index.get(file).copied().unwrap_or(usize::MAX));
            ready.reverse();
        }

        if sorted.len() == files.len() {
            return sorted;
        }

        let emitted = sorted.iter().cloned().collect::<HashSet<_>>();
        sorted.extend(files.iter().filter(|file| !emitted.contains(*file)).cloned());
        sorted
    }
}

#[derive(Debug, Clone)]
pub struct CompileResult {
    pub source: PathBuf,
    pub success: bool,
    pub output: Option<PathBuf>,
    pub error: Option<String>,
}

pub struct BuildSystem {
    compiler: IncrementalCompiler,
    detector: ChangeDetector,
}

impl BuildSystem {
    pub fn new(cache_dir: impl AsRef<Path>) -> Self {
        Self { compiler: IncrementalCompiler::new(cache_dir), detector: ChangeDetector::new() }
    }

    pub fn build(&mut self, targets: &[PathBuf], options: &CompileOptions) -> Result<BuildSummary> {
        let start = std::time::Instant::now();

        self.compiler.load_cache()?;

        // A target is current only under the whole key: this compiler, its
        // policy, the options, the target's bytes, those of every
        // dependency, and its recorded output.
        let stale: Vec<PathBuf> = targets
            .iter()
            .filter(|target| {
                self.compiler.needs_recompile(target, options)
                    || (self.detector.snapshots.contains_key(*target) && self.detector.has_changed(target))
            })
            .cloned()
            .collect();

        let mut to_rebuild: HashSet<PathBuf> = stale.iter().cloned().collect();
        for file in &stale {
            to_rebuild.extend(self.compiler.get_affected_files(file));
        }

        // Dependents outside `targets` belong to the build that names them:
        // this one counts its own, so the count of cached targets cannot
        // subtract past zero.
        let compiled = targets.iter().filter(|target| to_rebuild.contains(*target)).count();
        let cached = targets.len() - compiled;
        let failed = 0;

        self.compiler.save_cache()?;

        Ok(BuildSummary { total: targets.len(), cached, compiled, failed, duration: start.elapsed() })
    }
}

#[derive(Debug, Clone)]
pub struct BuildSummary {
    pub total: usize,
    pub cached: usize,
    pub compiled: usize,
    pub failed: usize,
    pub duration: std::time::Duration,
}

impl BuildSummary {
    pub fn print(&self) {
        println!("\n{}", "Build Summary:".bold());
        println!("  Total:    {}", self.total);
        println!("  Cached:   {}", self.cached.to_string().green());
        println!("  Compiled: {}", self.compiled.to_string().yellow());
        if self.failed > 0 {
            println!("  Failed:   {}", self.failed.to_string().red());
        }
        println!("  Time:     {:.2}s", self.duration.as_secs_f64());
    }
}

use colored::Colorize;

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn test_incremental_compiler() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("cache");

        let mut compiler = IncrementalCompiler::new(&cache_dir);

        let source = temp.path().join("test.cell");
        fs::write(&source, "module test;").unwrap();

        let options = CompileOptions { target: "riscv64".to_string(), debug: false };

        assert!(compiler.needs_recompile(&source, &options));

        let output = temp.path().join("test.o");
        fs::write(&output, "").unwrap();
        compiler.record_compilation(&source, &output, vec![], &options).unwrap();

        assert!(!compiler.needs_recompile(&source, &options));

        let key = source.to_string_lossy().to_string();
        compiler.unit_cache.get_mut(&key).unwrap().compilation_policy = "other-policy".into();
        assert!(compiler.needs_recompile(&source, &options));
        compiler.record_compilation(&source, &output, vec![], &options).unwrap();
        compiler.unit_cache.get_mut(&key).unwrap().compiler_version = "other-compiler".into();
        assert!(compiler.needs_recompile(&source, &options));
        compiler.record_compilation(&source, &output, vec![], &options).unwrap();

        fs::write(&source, "module test2;").unwrap();
        assert!(compiler.needs_recompile(&source, &options));
    }

    fn options() -> CompileOptions {
        CompileOptions { target: "riscv64".to_string(), debug: false }
    }

    /// [MED-24] A unit is current only while its recorded output is the
    /// file it was; an output that did not exist at recording is untracked.
    #[test]
    fn a_replaced_or_missing_output_invalidates_its_unit() {
        let temp = TempDir::new().unwrap();
        let mut compiler = IncrementalCompiler::new(temp.path().join("cache"));
        let source = temp.path().join("main.cell");
        let output = temp.path().join("main.o");
        fs::write(&source, "module main;").unwrap();
        fs::write(&output, "recorded").unwrap();
        compiler.record_compilation(&source, &output, vec![], &options()).unwrap();
        assert!(!compiler.needs_recompile(&source, &options()));

        fs::write(&output, "replaced").unwrap();
        assert!(compiler.needs_recompile(&source, &options()));

        fs::remove_file(&output).unwrap();
        assert!(compiler.needs_recompile(&source, &options()));

        // Recorded before any output existed: nothing is claimed about one.
        compiler.record_compilation(&source, &output, vec![], &options()).unwrap();
        assert!(!compiler.needs_recompile(&source, &options()));
    }

    /// [MED-24] File digests are full-strength and framed: equal bytes are
    /// equal from any path, and a length is never read as content.
    #[test]
    fn file_digests_follow_the_bytes_alone() {
        let temp = TempDir::new().unwrap();
        let first = temp.path().join("first.cell");
        let second = temp.path().join("second.cell");
        fs::write(&first, "module main;").unwrap();
        fs::write(&second, "module main;").unwrap();
        assert_eq!(compute_file_hash(&first).unwrap(), compute_file_hash(&second).unwrap());

        fs::write(&second, "module main;x").unwrap();
        assert_ne!(compute_file_hash(&first).unwrap(), compute_file_hash(&second).unwrap());
        assert_ne!(FileDigest::of(b""), FileDigest::of(&[0_u8; 8]));
        let recorded = serde_json::to_string(&FileDigest::of(b"module main;")).unwrap();
        assert_eq!(recorded.len(), 66);
        assert_eq!(serde_json::from_str::<FileDigest>(&recorded).unwrap(), FileDigest::of(b"module main;"));
    }

    /// [MED-24] The cache deletes an output only where it keeps outputs: a
    /// regular file of its own directory. A record naming another file, or
    /// a link to one, is dropped and the file stays.
    #[test]
    fn clean_cache_removes_only_outputs_inside_the_cache_directory() {
        let temp = TempDir::new().unwrap();
        let cache_dir = temp.path().join("cache");
        let mut compiler = IncrementalCompiler::new(&cache_dir);
        let source = temp.path().join("main.cell");
        fs::write(&source, "module main;").unwrap();

        let owned = cache_dir.join("main.o");
        let kept = temp.path().join("kept.o");
        let key = source.to_string_lossy().to_string();
        fs::write(&owned, "output").unwrap();
        fs::write(&kept, "keep me").unwrap();
        let mut outputs = vec![owned.clone(), kept.clone()];
        let mut expected = 2;
        #[cfg(unix)]
        let linked = cache_dir.join("linked.o");
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&kept, &linked).unwrap();
            outputs.push(linked.clone());
            expected += 1;
        }

        let mut aged = Vec::new();
        for output in outputs {
            compiler.record_compilation(&source, &output, vec![], &options()).unwrap();
            let mut unit = compiler.unit_cache.get(&key).cloned().expect("the recorded unit");
            unit.timestamp = SystemTime::UNIX_EPOCH;
            aged.push(unit);
        }
        compiler.unit_cache.clear();
        for (index, unit) in aged.into_iter().enumerate() {
            compiler.unit_cache.insert(format!("unit-{index}"), unit);
        }

        // An age no duration holds is not an overflow, and expires nothing.
        assert_eq!(compiler.clean_cache(u64::MAX).unwrap(), 0);
        assert!(owned.exists());

        assert_eq!(compiler.clean_cache(0).unwrap(), expected);
        assert!(!owned.exists(), "an output of the cache directory is removed");
        assert_eq!(fs::read_to_string(&kept).unwrap(), "keep me", "a record naming a file outside the cache deletes nothing");
        #[cfg(unix)]
        assert!(linked.symlink_metadata().is_ok(), "a link is left alone");

        // Nothing stale: nothing removed.
        assert_eq!(compiler.clean_cache(1).unwrap(), 0);
    }

    /// [MED-24] A build counts its own targets: dependents outside the
    /// target list are not subtracted from them.
    #[test]
    fn build_counts_cached_targets_without_subtracting_past_zero() {
        let temp = TempDir::new().unwrap();
        let mut system = BuildSystem::new(temp.path().join("cache"));
        let library = temp.path().join("library.cell");
        let application = temp.path().join("application.cell");
        let library_output = temp.path().join("library.o");
        let application_output = temp.path().join("application.o");
        fs::write(&library, "module library;").unwrap();
        fs::write(&application, "module application;").unwrap();
        fs::write(&library_output, "library output").unwrap();
        fs::write(&application_output, "application output").unwrap();
        // `application` depends on `library` and is never a target.
        system.compiler.record_compilation(&library, &library_output, vec![], &options()).unwrap();
        system.compiler.record_compilation(&application, &application_output, vec![library.clone()], &options()).unwrap();

        assert_eq!(system.build(std::slice::from_ref(&library), &options()).unwrap().cached, 1);

        // The library changed: it is rebuilt, and so would its dependent be.
        fs::write(&library, "module library_changed;").unwrap();
        let summary = system.build(std::slice::from_ref(&library), &options()).unwrap();
        assert_eq!((summary.total, summary.cached, summary.compiled), (1, 0, 1));
        assert_eq!(system.build(&[], &options()).unwrap().compiled, 0);

        // Other options are another key, as is a missing output.
        fs::write(&library_output, "rebuilt").unwrap();
        let mut system = BuildSystem::new(temp.path().join("other-cache"));
        system.compiler.record_compilation(&library, &library_output, vec![], &options()).unwrap();
        assert_eq!(system.build(std::slice::from_ref(&library), &options()).unwrap().cached, 1);
        let debug = CompileOptions { target: "riscv64".to_string(), debug: true };
        assert_eq!(system.build(std::slice::from_ref(&library), &debug).unwrap().cached, 0);
        fs::remove_file(&library_output).unwrap();
        assert_eq!(system.build(&[library], &options()).unwrap().cached, 0);
    }

    #[test]
    fn test_dependency_graph() {
        let mut graph = DependencyGraph::default();

        graph.dependents.entry("a.cell".into()).or_default().insert("b.cell".into());
        graph.dependents.entry("a.cell".into()).or_default().insert("c.cell".into());

        let mut compiler = IncrementalCompiler::new("/tmp/cache");
        compiler.dep_graph = graph;
        let affected = compiler.get_affected_files(Path::new("a.cell"));

        assert!(affected.contains(&PathBuf::from("b.cell")));
        assert!(affected.contains(&PathBuf::from("c.cell")));
    }

    #[test]
    fn parallel_compiler_orders_dependencies_before_dependents() {
        let mut compiler = ParallelCompiler::new("/tmp/cellscript-incremental-topo", 4);
        let token = PathBuf::from("token.cell");
        let registry = PathBuf::from("registry.cell");
        let app = PathBuf::from("app.cell");
        let standalone = PathBuf::from("standalone.cell");

        compiler.compiler.dep_graph.dependencies.insert(app.clone(), HashSet::from([registry.clone()]));
        compiler.compiler.dep_graph.dependencies.insert(registry.clone(), HashSet::from([token.clone()]));

        let sorted = compiler.topological_sort(&[app.clone(), registry.clone(), token.clone(), standalone]);
        let token_index = sorted.iter().position(|file| file == &token).expect("token present");
        let registry_index = sorted.iter().position(|file| file == &registry).expect("registry present");
        let app_index = sorted.iter().position(|file| file == &app).expect("app present");

        assert!(token_index < registry_index, "dependency must precede dependent: {sorted:?}");
        assert!(registry_index < app_index, "dependency must precede dependent: {sorted:?}");
    }

    #[test]
    fn parallel_compiler_keeps_cycle_members_in_input_order_after_acyclic_prefix() {
        let mut compiler = ParallelCompiler::new("/tmp/cellscript-incremental-cycle", 4);
        let a = PathBuf::from("a.cell");
        let b = PathBuf::from("b.cell");
        let root = PathBuf::from("root.cell");

        compiler.compiler.dep_graph.dependencies.insert(a.clone(), HashSet::from([b.clone()]));
        compiler.compiler.dep_graph.dependencies.insert(b.clone(), HashSet::from([a.clone()]));

        let sorted = compiler.topological_sort(&[a.clone(), root.clone(), b.clone()]);
        assert_eq!(sorted, vec![root, a, b]);
    }

    #[test]
    fn test_change_detector() {
        let temp = TempDir::new().unwrap();
        let file = temp.path().join("test.txt");
        fs::write(&file, "hello").unwrap();

        let mut detector = ChangeDetector::new();
        detector.snapshot(&file).unwrap();

        assert!(!detector.has_changed(&file));

        fs::write(&file, "world").unwrap();
        assert!(detector.has_changed(&file));
    }
}
