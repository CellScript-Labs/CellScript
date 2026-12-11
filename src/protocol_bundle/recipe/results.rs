//! Project typed Recipe results onto the existing ProtocolBundle role claims.

use super::*;
use crate::protocol_bundle::{
    ProtocolBundleInput, ProtocolClosedRoleBinding, ProtocolClosedRoleKind, ProtocolClosedRoleSource, ProtocolPhysicalRoleRef,
    ProtocolRoleBinding, ProtocolRoleCorrespondence, ProtocolRoleOwnership, ProtocolRoleSchemaIdentity, PROTOCOL_CLOSED_ROLE_SCHEMA,
};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeTypedResult {
    pub output: RecipeRole,
    pub schema: ProtocolRoleSchemaIdentity,
    pub consumers: Vec<String>,
}

impl RecipePlan {
    /// Add closed role declarations to an independent-assurance bundle draft.
    /// The ordinary bundle checker admits the declarations and their schemas.
    pub fn bind_typed_results(&self, bundle: &mut ProtocolBundleInput) -> Result<()> {
        if self.typed_results.is_empty() {
            return Ok(());
        }
        let mut entries = BTreeMap::new();
        for (name, entry) in &self.entries {
            let index = self.entry_index(name, entry)?;
            let artifact = unique(
                bundle.artifacts.iter().filter(|artifact| {
                    artifact.entry == entry.entry
                        && artifact.script_role == entry.script_role
                        && artifact.deployment.script == entry.script
                        && bundle.roles.iter().any(|role| {
                            role.artifact == artifact.id && role.location == entry.location && role.index as usize == index
                        })
                }),
                &format!("entry for Action '{name}'"),
            )?;
            entries.insert(name.as_str(), artifact.id.as_str());
        }
        let mut additions = Vec::new();
        for (_, binding) in self.project_typed_results(&entries, &bundle.roles)? {
            if let Some(existing) = bundle.closed_roles.iter().find(|existing| existing.role_id == binding.role_id) {
                let mut existing = existing.clone();
                existing.consumers.sort();
                if existing != binding {
                    return Err(CompileError::without_span(format!(
                        "Recipe typed result '{}' conflicts with an existing binding",
                        binding.role_id
                    )));
                }
            } else {
                additions.push(binding);
            }
        }
        bundle.closed_roles.extend(additions);
        Ok(())
    }

    pub(super) fn check_typed_result_claims(&self, entries: &BTreeMap<&str, &str>, bundle: &ResolvedProtocolBundle) -> Result<()> {
        for (_, binding) in self.project_typed_results(entries, &bundle.roles)? {
            for participant in std::iter::once(&binding.provider).chain(&binding.consumers) {
                if !bundle.artifacts.iter().any(|artifact| {
                    artifact.id == participant.artifact && artifact.schema_contracts.contains(&binding.schema_identity)
                }) {
                    return Err(CompileError::without_span(format!(
                        "Recipe typed result '{}' differs from the compiled schema of '{}'",
                        binding.role_id, participant.artifact
                    )));
                }
            }
        }
        Ok(())
    }

    pub(super) fn check_typed_results(&self, bundle: &ResolvedProtocolBundle, entries: &BTreeMap<&str, &str>) -> Result<()> {
        for (index, expected) in self.project_typed_results(entries, &bundle.roles)? {
            let observed = bundle.closed_roles.iter().find(|role| role.role_id == expected.role_id).ok_or_else(|| {
                CompileError::without_span(format!("Recipe typed result '{}' has no checked binding", expected.role_id))
            })?;
            let source = ProtocolClosedRoleSource::Cell { location: ProtocolCellLocation::Output, index };
            let expected_readers: BTreeSet<_> =
                expected.consumers.iter().map(|reader| (reader.artifact.as_str(), reader.claim.as_str())).collect();
            let observed_readers: BTreeSet<_> =
                observed.consumers.iter().map(|reader| (reader.artifact.as_str(), reader.claim.as_str())).collect();
            if observed.source != source
                || observed.schema_identity != expected.schema_identity
                || observed.provider.artifact != expected.provider.artifact
                || observed.provider.claim != expected.provider.claim
                || observed_readers != expected_readers
                || observed.consumers.len() != expected.consumers.len()
            {
                return Err(CompileError::without_span(format!(
                    "Recipe typed result '{}' differs from the checked binding",
                    expected.role_id
                )));
            }
        }
        Ok(())
    }

    fn project_typed_results(
        &self,
        entries: &BTreeMap<&str, &str>,
        roles: &[ProtocolRoleBinding],
    ) -> Result<Vec<(u32, ProtocolClosedRoleBinding)>> {
        self.typed_results
            .iter()
            .map(|(name, result)| {
                let index = u32::try_from(self.output_index(&result.output.action, &result.output.port)?)
                    .map_err(|_| CompileError::without_span(format!("Recipe typed result '{name}' exceeds the Cell index range")))?;
                let project = |action: &str, ownership| -> Result<_> {
                    let artifact = entries[action];
                    let role = unique(
                        roles.iter().filter(|role| {
                            role.artifact == artifact
                                && role.location == ProtocolCellLocation::Output
                                && role.index == index
                                && role.ownership == ownership
                                && role.resource_identity.as_ref() == Some(&result.schema.type_name)
                        }),
                        &format!("output claim for Action '{action}' and typed result '{name}'"),
                    )?;
                    Ok(ProtocolPhysicalRoleRef { artifact: artifact.into(), claim: role.name.clone() })
                };
                let provider = project(&result.output.action, ProtocolRoleOwnership::Exclusive)?;
                let mut consumers = result
                    .consumers
                    .iter()
                    .map(|action| project(action, ProtocolRoleOwnership::SharedRead))
                    .collect::<Result<Vec<_>>>()?;
                consumers.sort();
                Ok((
                    index,
                    ProtocolClosedRoleBinding {
                        schema: PROTOCOL_CLOSED_ROLE_SCHEMA.into(),
                        role_id: name.clone(),
                        kind: ProtocolClosedRoleKind::Cell,
                        schema_identity: result.schema.clone(),
                        provider,
                        consumers,
                        correspondence: ProtocolRoleCorrespondence::ExactPhysicalBinding,
                    },
                ))
            })
            .collect()
    }
}

fn unique<T>(mut matches: impl Iterator<Item = T>, description: &str) -> Result<T> {
    let first = matches.next().ok_or_else(|| CompileError::without_span(format!("Recipe has no {description}")))?;
    if matches.next().is_some() {
        return Err(CompileError::without_span(format!("Recipe has multiple candidates for {description}")));
    }
    Ok(first)
}
