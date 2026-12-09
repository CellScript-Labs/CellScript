use anyhow::Result;
use camino::Utf8Path;
use cellscript::{
    package::frozen_interface::{compile_module, compile_ordinary_module, EntrySelection, FrozenCompiledModule, FrozenPackageModule},
    ArtifactAssurance, CompileMetadata, CompileOptions,
};
use std::{fs, path::Path};

pub enum FrozenArtifact {
    Compiled(Box<FrozenCompiledModule>),
    Independent(Box<FrozenPackageModule>),
}

impl FrozenArtifact {
    pub fn compile(package: &Utf8Path, environment: &str, selection: EntrySelection, assurance: ArtifactAssurance) -> Result<Self> {
        let options = CompileOptions::default();
        Ok(match assurance {
            ArtifactAssurance::Compiled => {
                Self::Compiled(Box::new(compile_ordinary_module(package, environment, options, selection)?))
            }
            ArtifactAssurance::Independent => Self::Independent(Box::new(compile_module(package, environment, options, selection)?)),
        })
    }

    pub fn code(&self) -> &[u8] {
        match self {
            Self::Compiled(module) => module.artifact(),
            Self::Independent(module) => module.bundle()[0],
        }
    }

    pub fn context_bytes(&self) -> Result<Vec<u8>> {
        Ok(match self {
            Self::Compiled(module) => module.context_bytes()?,
            Self::Independent(module) => module.context_bytes()?,
        })
    }

    pub fn write(&self, directory: &Path, name: &str) -> Result<CompileMetadata> {
        fs::create_dir_all(directory)?;
        let metadata = match self {
            Self::Compiled(module) => {
                fs::write(directory.join(format!("{name}.elf")), module.artifact())?;
                fs::write(directory.join(format!("{name}.elf.meta.json")), serde_json::to_vec(module.metadata())?)?;
                module.metadata().clone()
            }
            Self::Independent(module) => {
                for (suffix, bytes) in
                    ["elf", "elf.meta.json", "elf.lowering.json", "elf.sourcemap.json"].into_iter().zip(module.bundle())
                {
                    fs::write(directory.join(format!("{name}.{suffix}")), bytes)?;
                }
                serde_json::from_slice(module.bundle()[1])?
            }
        };
        fs::write(directory.join(format!("{name}.context.json")), self.context_bytes()?)?;
        Ok(metadata)
    }
}
