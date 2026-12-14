//! Exact machine profiles for helpers that use the entry's s11 cache.
//! Record labels 40 and 41 are reserved for the SourceView decoder.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Helper {
    Lock,
    Type,
    Data,
    Presence,
    Count,
    Capacity,
}

impl Helper {
    pub(super) fn for_entry(owner: &str) -> Option<Self> {
        Some(match owner {
            "runtime:__ckb_cell_lock_size" => Self::Lock,
            "runtime:__ckb_cell_type_size" => Self::Type,
            "runtime:__ckb_cell_data_size" => Self::Data,
            "runtime:__ckb_cell_has_type" => Self::Presence,
            "runtime:__ckb_cell_count" => Self::Count,
            "runtime:__ckb_cell_capacity" => Self::Capacity,
            _ => return None,
        })
    }
}

impl Decoder<'_> {
    pub(super) fn context_helper(
        &mut self,
        helper: Helper,
        hot: bool,
        ambient: bool,
        input_hashes: bool,
        abort: u64,
    ) -> Result<(), CheckerError> {
        use Helper::*;
        let header = if hot { 72 } else { 24 };
        if helper == Capacity && ambient {
            self.capacity_hit(header)?;
        }
        let probe = matches!(helper, Count | Presence);
        let frame = if probe { 64 } else { 32 };
        self.addi(2, 2, -frame)?;
        self.cache_store(1, 2, (frame - 8) as u32)?;
        self.cache_decode_source(0)?;
        if !matches!(helper, Data | Capacity) {
            // The decoder above rejects all but the six SourceView tags.
            self.li(5, 4)?;
            self.cache_branch(0, 7, 5, 0)?;
        }
        if probe {
            self.cache_store(7, 2, 0)?;
        }
        match helper {
            Count => self.count_prefix(header, hot, ambient, ambient && input_hashes)?,
            Capacity => self.capacity_syscall()?,
            Presence => {
                self.cache_store(6, 2, 8)?;
                if ambient {
                    self.start_prefix(header + 936, 4, 32, hot)?;
                } else {
                    self.li(5, 32)?;
                    self.cache_store(5, 2, 16)?;
                    self.addi(10, 2, 24)?;
                    self.addi(11, 2, 16)?;
                }
                self.li(12, 0)?;
                self.cache_load(13, 2, 8)?;
                self.cache_load(14, 2, 0)?;
                self.li(15, 5)?;
                self.constant(17, 2081)?;
                self.exact(0x73)?;
                self.li(5, 2)?;
                self.cache_branch(0, 10, 5, 4)?;
                self.cache_branch(1, 10, 0, 0)?;
                self.cache_load(5, if ambient { 16 } else { 2 }, 16)?;
                self.li(6, 32)?;
                self.cache_branch(1, 5, 6, 0)?;
                self.li(10, 1)?;
                if ambient {
                    self.cache_store(10, 16, 24)?;
                }
                self.cache_jump(5)?;
                self.cache_label(4);
                self.li(10, 0)?;
                self.cache_label(5);
            }
            Lock | Type | Data => {
                let (offset, kind, capacity) = match helper {
                    Lock => (0, 2, 256),
                    Type => (312, 3, 256),
                    _ => (624, 0, 16),
                };
                if ambient {
                    self.start_prefix(header + offset, kind, capacity, false)?;
                } else {
                    self.li(5, 0)?;
                    self.cache_store(5, 2, 8)?;
                    self.addi(10, 2, 16)?;
                    self.addi(11, 2, 8)?;
                }
                self.li(12, 0)?;
                self.addi(13, 6, 0)?;
                self.addi(14, 7, 0)?;
                if helper == Data {
                    self.constant(17, 2092)?;
                    self.exact(0x73)?;
                    self.li(5, 3)?;
                    self.sub(6, 10, 5)?;
                    self.cache_branch(0, 6, 0, 4)?;
                    self.cache_branch(0, 10, 0, 4)?;
                    self.cache_jump(1)?;
                    self.cache_label(4);
                } else {
                    self.li(15, if helper == Lock { 2 } else { 4 })?;
                    self.constant(17, 2081)?;
                    self.exact(0x73)?;
                    self.cache_branch(1, 10, 0, 1)?;
                }
                if ambient {
                    self.cache_load(10, 16, 16)?;
                    self.li(5, capacity)?;
                    self.cache_branch(7, 5, 10, 5)?;
                    self.cache_store(5, 16, 16)?;
                    self.cache_label(5);
                    self.li(5, 1)?;
                    self.cache_store(5, 16, 24)?;
                    self.cache_store(16, 27, 8)?;
                    if hot {
                        self.cache_refresh()?;
                    }
                } else {
                    self.cache_load(10, 2, 8)?;
                }
            }
        }
        self.li(11, 0)?;
        self.cache_jump(2)?;
        self.cache_label(0);
        if helper == Capacity {
            self.li(10, 44)?;
            self.addi(11, 10, 0)?;
            self.cache_jump(2)?;
            self.cache_label(1);
            self.li(10, 44)?;
            self.addi(11, 10, 0)?;
        } else {
            self.cache_failure(44, abort)?;
            if !probe {
                self.cache_label(1);
                self.cache_failure(3, abort)?;
            }
        }
        self.cache_label(2);
        self.cache_load(1, 2, frame - 8)?;
        self.addi(2, 2, frame)?;
        self.exact(0x8067)
    }

    fn invalidate_mirror(&mut self) -> Result<(), CheckerError> {
        self.cache_branch(1, 26, 16, 6)?;
        self.li(26, 0)?;
        self.cache_label(6);
        Ok(())
    }
    fn start_prefix(&mut self, offset: i32, kind: u32, capacity: u32, invalidate: bool) -> Result<(), CheckerError> {
        self.addi(16, 27, offset)?;
        if invalidate {
            self.invalidate_mirror()?;
        }
        self.cache_store(0, 16, 24)?;
        self.cache_store(10, 16, 0)?;
        self.cache_store(0, 16, 8)?;
        self.li(5, kind)?;
        self.cache_store(5, 16, 32)?;
        self.li(5, capacity)?;
        self.cache_store(5, 16, 16)?;
        self.addi(10, 16, 56)?;
        self.addi(11, 16, 16)
    }
    // Six lanes of 40 bytes fit in the 256-byte payload. The producer
    // enters only after validating tag 1, 2, 3, 5 or 6. The consumer checks
    // the unsigned lane index before multiplying by the stride.
    fn capacity_lane_offset(&mut self, reader: bool) -> Result<(), CheckerError> {
        self.immediate(0x13, 5, 5, 10, 32)?;
        self.addi(5, 5, -1)?;
        if reader {
            self.li(6, 6)?;
            self.cache_branch(7, 5, 6, 10)?;
        }
        self.li(6, 40)?;
        self.register(0, 1, 5, 5, 6)?;
        self.add(16, 16, 5)
    }
    fn count_prefix(&mut self, header: i32, hot: bool, ambient: bool, hashes: bool) -> Result<(), CheckerError> {
        if ambient {
            self.addi(16, 27, header + 312)?;
            self.cache_load(5, 16, 24)?;
            self.cache_branch(0, 5, 0, 7)?;
            self.cache_load(5, 16, 32)?;
            self.li(6, 5)?;
            self.cache_branch(0, 5, 6, 8)?;
            self.cache_label(7);
            if hot {
                self.invalidate_mirror()?;
            }
            if hashes {
                self.cache_store(0, 16, 16)?;
            }
            for lane in 0..6 {
                self.cache_store(0, 16, 56 + 40 * lane)?;
            }
            self.li(5, 5)?;
            self.cache_store(5, 16, 32)?;
            self.li(5, 1)?;
            self.cache_store(5, 16, 24)?;
            self.cache_label(8);
            self.capacity_lane_offset(false)?;
        }
        if hashes {
            self.li(30, 8)?;
            self.li(15, 0)?;
            self.cache_load(14, 2, 0)?;
            self.li(5, 1)?;
            self.cache_branch(1, 14, 5, 14)?;
            self.li(30, 32)?;
            self.li(15, 3)?;
            self.cache_label(14);
        }
        self.cache_store(0, 2, 8)?;
        self.cache_label(9);
        if hashes {
            self.cache_store(30, 2, 16)?;
        } else {
            self.li(5, 8)?;
            self.cache_store(5, 2, 16)?;
        }
        self.addi(10, 2, 24)?;
        self.addi(11, 2, 16)?;
        self.li(12, 0)?;
        self.cache_load(13, 2, 8)?;
        if !hashes {
            self.cache_load(14, 2, 0)?;
            self.li(15, 0)?;
        }
        self.constant(17, 2081)?;
        self.exact(0x73)?;
        self.li(5, 1)?;
        self.cache_branch(0, 10, 5, 11)?;
        self.cache_branch(1, 10, 0, 0)?;
        self.cache_load(5, 2, 16)?;
        if hashes {
            self.cache_branch(1, 5, 30, 0)?;
            self.cache_load(5, 2, 8)?;
            self.cache_branch(0, 15, 0, 15)?;
            self.li(6, 2)?;
            self.cache_branch(7, 5, 6, 12)?;
            // The two 32-byte blocks occupy the payloads of lanes 0 and 3.
            self.li(6, 120)?;
            self.register(0, 1, 6, 5, 6)?;
            self.add(6, 16, 6)?;
            for off in (0..32).step_by(8) {
                self.cache_load(7, 2, 24 + off)?;
                self.cache_store(7, 6, 64 + off as u32)?;
            }
            self.cache_jump(12)?;
            self.cache_label(15);
        } else {
            self.li(6, 8)?;
            self.cache_branch(1, 5, 6, 0)?;
            self.cache_load(5, 2, 8)?;
        }
        if ambient {
            self.li(6, 4)?;
            self.cache_branch(7, 5, 6, 12)?;
            self.immediate(0x13, 1, 6, 5, 3)?;
            self.add(6, 16, 6)?;
            self.cache_load(7, 2, 24)?;
            self.cache_store(7, 6, 64)?;
            self.cache_label(12);
        }
        self.addi(5, 5, 1)?;
        self.cache_branch(0, 5, 0, 0)?;
        self.cache_store(5, 2, 8)?;
        self.cache_jump(9)?;
        self.cache_label(11);
        self.cache_load(10, 2, 8)?;
        if !ambient {
            return Ok(());
        }
        if hashes {
            self.cache_branch(0, 15, 0, 16)?;
            self.cache_store(10, 16, 16)?;
            self.cache_jump(17)?;
            self.cache_label(16);
        }
        self.li(5, 4)?;
        self.cache_branch(7, 10, 5, 13)?;
        self.addi(5, 10, 0)?;
        self.cache_label(13);
        self.cache_store(5, 16, 56)?;
        if hashes {
            self.cache_label(17);
        }
        Ok(())
    }
    fn capacity_hit(&mut self, header: i32) -> Result<(), CheckerError> {
        self.addi(16, 27, header + 312)?;
        self.cache_load(5, 16, 24)?;
        self.cache_branch(0, 5, 0, 10)?;
        self.cache_load(5, 16, 32)?;
        self.li(6, 5)?;
        self.cache_branch(1, 5, 6, 10)?;
        self.capacity_lane_offset(true)?;
        self.immediate(0x13, 1, 5, 10, 32)?;
        self.immediate(0x13, 5, 5, 5, 32)?;
        self.cache_load(6, 16, 56)?;
        self.cache_branch(7, 5, 6, 10)?;
        self.immediate(0x13, 1, 5, 5, 3)?;
        self.add(5, 16, 5)?;
        self.cache_load(10, 5, 64)?;
        self.li(11, 0)?;
        self.exact(0x8067)?;
        self.cache_label(10);
        Ok(())
    }
    fn capacity_syscall(&mut self) -> Result<(), CheckerError> {
        self.li(5, 8)?;
        self.cache_store(5, 2, 8)?;
        self.addi(10, 2, 16)?;
        self.addi(11, 2, 8)?;
        self.li(12, 0)?;
        self.addi(13, 6, 0)?;
        self.addi(14, 7, 0)?;
        self.li(15, 0)?;
        self.constant(17, 2081)?;
        self.exact(0x73)?;
        self.cache_branch(1, 10, 0, 1)?;
        self.cache_load(10, 2, 16)
    }
}
