// SPDX-License-Identifier: MIT
//! A closed byte relation for creation IDs. The observation concerns the
//! concrete output Script only. It confers no data schema or lifecycle rights.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DerivedTypeId {
    pub producer: ProtocolDeploymentIdentity,
    pub reader_handle_hash: String,
    pub index: u32,
    pub reader_index: u32,
}

#[derive(Debug, Serialize)]
pub struct TypeIdObservation {
    pub index: u32,
    pub reader_index: u32,
    pub reader_handle_hash: String,
    pub code_cell_dep: ProtocolCellDep,
    pub script_hash: String,
    pub identifier: String,
}

impl DerivedTypeId {
    pub(super) fn validate(&self) -> Result<()> {
        validate_deployment(&self.producer)?;
        canonical_raw_hash32(&self.reader_handle_hash, "reader handle hash")?;
        Ok(())
    }

    pub(super) fn check(
        &self,
        bundle: &ResolvedProtocolBundle,
        projections: &BTreeMap<String, producer::Projection>,
        role: &ProtocolRoleBinding,
        cell: &ProtocolCellSlot,
    ) -> std::result::Result<TypeIdObservation, (&'static str, &'static str)> {
        let tx = &bundle.transaction;
        let deployment = &self.producer;
        let script = &deployment.script;
        let dep = &deployment.code_cell_dep;
        let Some(reader) = bundle.artifacts.iter().find(|a| a.id == role.artifact) else {
            return Err(("RC305", "missing independent reader"));
        };
        if deployment.network != bundle.network
            || role.location != ProtocolCellLocation::Output
            || role.ownership != ProtocolRoleOwnership::SharedRead
            || role.index != self.index
            || self.index == self.reader_index
            || role.expected_type.as_ref() != Some(script)
            || cell.r#type.as_ref() != Some(script)
            || reader.script_role != ProtocolScriptRole::Type
            || reader.exact_handle_hash.as_ref() != Some(&self.reader_handle_hash)
        {
            return Err(("RC208", "creation ID requires the pinned Type, reader and shared output"));
        }
        let width = (script.args.len() - 2) / 2;
        if dep.dep_type != ProtocolDepType::Code || script.hash_type == "type" || !matches!(width, 20 | 32) {
            return Err(("RC305", "creation ID requires direct immutable code and exact 20 or 32 byte arguments"));
        }
        if script.code_hash.strip_prefix("0x") != Some(deployment.artifact_hash.as_str()) {
            return Err(("RC208", "producer code does not match its immutable hash"));
        }
        let consumer = &reader.deployment.script;
        let single_creation = |script: &ProtocolScriptIdentity| {
            !tx.inputs.iter().any(|c| c.r#type.as_ref() == Some(script))
                && tx.outputs.iter().filter(|c| c.r#type.as_ref() == Some(script)).count() == 1
        };
        if !bundle.roles.iter().any(|r| {
            r.artifact == role.artifact
                && r.location == ProtocolCellLocation::Output
                && r.index == self.reader_index
                && r.ownership == ProtocolRoleOwnership::Exclusive
                && r.expected_type.as_ref() == Some(consumer)
        }) || !single_creation(script)
            || !single_creation(consumer)
            || tx.outputs.get(self.reader_index as usize).and_then(|c| c.r#type.as_ref()) != Some(consumer)
            || !tx.cell_deps.contains(dep)
            || tx.cell_deps.iter().filter(|actual| actual.out_point == dep.out_point).count() != 1
            || dep.out_point == reader.deployment.code_cell_dep.out_point
        {
            return Err(("RC209", "creation requires distinct, output-only groups and one exact producer dependency"));
        }
        let Some(first) = tx.inputs.first() else {
            return Err(("RC209", "creation requires input zero"));
        };
        let (Some(point), Some(since)) = (&first.out_point, first.since) else {
            return Err(("RC305", "creation requires a complete first CellInput"));
        };
        let hash = point.tx_hash.strip_prefix("0x").and_then(crate::hex_decode).ok_or(("RC305", "invalid first OutPoint hash"))?;
        let mut preimage = Vec::with_capacity(52);
        preimage.extend_from_slice(&since.to_le_bytes());
        preimage.extend_from_slice(&hash);
        preimage.extend_from_slice(&point.index.to_le_bytes());
        preimage.extend_from_slice(&u64::from(self.index).to_le_bytes());
        let expected = ckb_blake2b256(&preimage);
        if script.args[2..] != hex_encode(&expected[..width]) {
            return Err(("RC210", "creation ID differs from the first CellInput and absolute output index"));
        }
        let script_hash =
            crate::script_handle::ckb_script_identity_hash(script).map_err(|_| ("RC305", "unsupported producer Script"))?;
        if consumer.args != script_hash {
            return Err(("RC208", "reader arguments must pin the complete producer Script hash"));
        }
        if !projections.get(&role.artifact).is_some_and(|p| {
            p.type_hash_reads.contains(&u64::from(self.index)) && p.type_args_reads.contains(&u64::from(self.reader_index))
        }) {
            return Err(("RC305", "reader lacks static output Type hash and exact argument reads"));
        }
        Ok(TypeIdObservation {
            index: self.index,
            reader_index: self.reader_index,
            reader_handle_hash: self.reader_handle_hash.clone(),
            code_cell_dep: dep.clone(),
            script_hash,
            identifier: script.args.clone(),
        })
    }
}
