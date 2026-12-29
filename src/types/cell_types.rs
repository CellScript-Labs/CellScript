use super::{identity_condition, type_repr, ResourcePolicy, TypeChecker, TypeEnv};
use crate::ast::{
    parse_bounded_collection_type, BoundedCollectionKind, Capability, CapabilityOperation, DestructionPolicy, Expr, IdentityPolicy,
    Type,
};
use crate::error::{CompileError, Result, Span};
use crate::resolve::TypeDef;
use std::collections::HashSet;

impl TypeChecker<'_> {
    pub(super) fn lifecycle_kernel(&self, value: &crate::ast::LifecycleStmt) -> Result<Vec<crate::ast::Stmt>> {
        let identity = match value {
            crate::ast::LifecycleStmt::Fresh(fresh) => {
                Some(self.resolve_operation_identity(&fresh.ty, fresh.identity.as_ref(), false, fresh.span, "fresh")?)
            }
            _ => None,
        };
        value.kernel(identity.as_ref())
    }

    pub(super) fn base_type_name(ty: &Type) -> Option<&str> {
        match ty {
            Type::Applied(application) => Some(&application.constructor),
            Type::Named(name) => Some(name.as_str()),
            Type::Ref(inner) | Type::MutRef(inner) => Self::base_type_name(inner),
            _ => None,
        }
    }

    pub(super) fn resolve_resource_policy(&self, name: &str) -> Option<ResourcePolicy> {
        if let Some(policy) = self.resource_policies.get(name) {
            return Some(policy.clone());
        }
        let (resolver, module) = (self.resolver?, self.current_module.as_ref()?);
        match resolver.resolve_type(module, name)? {
            TypeDef::Resource(def) => Some(ResourcePolicy::from(&def)),
            TypeDef::Struct(_) | TypeDef::Enum(_) => None,
        }
    }

    pub(super) fn validate_claim_output(&self, output: &Type, span: Span) -> Result<()> {
        let error = || CompileError::new("claim_to requires a named resource result", span);
        let Type::Named(name) = output else { return Err(error()) };
        let target = self.resolve_resource_policy(name).ok_or_else(error)?;
        if target.claim_output.is_some() {
            return Err(CompileError::new("claim_to cannot target a claimable resource", span));
        }
        Ok(())
    }

    pub(super) fn require_named_linear_cell_operand(
        &mut self,
        env: &mut TypeEnv,
        expr: &Expr,
        operation: &str,
        span: Span,
    ) -> Result<(Type, String)> {
        let ty = self.infer_expr(env, expr)?;
        if !self.is_linear_type(&ty) || self.contains_collection_owner(&ty) {
            return Err(CompileError::new(format!("{} requires a cell-backed linear value", operation), span));
        }
        match expr {
            Expr::Identifier(name) => {
                self.reject_active_borrow_root_lifecycle(name, operation, span)?;
                Ok((ty, name.clone()))
            }
            _ => Err(CompileError::new(
                format!("{} requires a named cell-backed value so the compiler can track linear ownership", operation),
                span,
            )),
        }
    }

    pub(super) fn resolve_capabilities(&self, name: &str) -> Option<HashSet<Capability>> {
        if let Some(capabilities) = self.type_capabilities.get(name) {
            return Some(capabilities.clone());
        }
        let (resolver, module) = (self.resolver?, self.current_module.as_ref()?);
        match resolver.resolve_type(module, name)? {
            TypeDef::Resource(resource) => Some(resource.capabilities.into_iter().collect()),
            TypeDef::Struct(_) | TypeDef::Enum(_) => None,
        }
    }

    fn resolve_identity_policy(&self, name: &str) -> Option<IdentityPolicy> {
        if let Some(identity) = self.type_identities.get(name) {
            return Some(identity.clone());
        }
        let (resolver, module) = (self.resolver?, self.current_module.as_ref()?);
        match resolver.resolve_type(module, name)? {
            TypeDef::Resource(resource) => Some(resource.identity),
            TypeDef::Struct(_) | TypeDef::Enum(_) => None,
        }
    }

    pub(super) fn resolve_operation_identity(
        &self,
        type_name: &str,
        requested: Option<&IdentityPolicy>,
        require_unique: bool,
        span: Span,
        operation: &str,
    ) -> Result<IdentityPolicy> {
        let declared = self.resolve_identity_policy(type_name).ok_or_else(|| {
            CompileError::new(format!("{operation} identity requires a resolved Cell declaration for '{type_name}'"), span)
        })?;
        let requested = requested.unwrap_or(&declared);
        if declared == *requested && !(require_unique && declared == IdentityPolicy::None) {
            return Ok(declared);
        }
        let required = identity_condition(requested);
        let provided = identity_condition(&declared);
        Err(CompileError::new(
            format!(
                "{} rejected for type '{}': required identity condition '{}'; provided '{}'; missing '{}'; capability-set version {}; entailment version {}",
                operation,
                type_name,
                required,
                provided,
                required,
                Capability::REGISTRY_VERSION,
                CapabilityOperation::ENTAILMENT_VERSION
            ),
            span,
        ))
    }

    pub(super) fn require_capability_operation(
        &self,
        ty: &Type,
        operation: CapabilityOperation,
        requested_identity: Option<&IdentityPolicy>,
        span: Span,
    ) -> Result<()> {
        let Some(type_name) = Self::base_type_name(ty) else {
            return Err(CompileError::new(format!("{} requires a cell-backed value", operation.as_str()), span));
        };
        let Some(capabilities) = self.resolve_capabilities(type_name) else {
            return Err(CompileError::new(format!("{} requires a cell-backed value", operation.as_str()), span));
        };
        let entailment = operation.evaluate(&capabilities);
        let declared_identity = self.resolve_identity_policy(type_name).unwrap_or_default();
        let identity_matches = !operation.requires_identity_preservation()
            || requested_identity
                .is_some_and(|requested| *requested == declared_identity && !matches!(&declared_identity, IdentityPolicy::None));
        if entailment.missing.is_empty() && identity_matches {
            return Ok(());
        }

        let mut required = entailment.required.iter().map(|capability| capability.as_str().to_string()).collect::<Vec<_>>();
        if operation.requires_identity_preservation() {
            required.push("identity-preservation".to_string());
        }
        let mut provided = capabilities.iter().copied().collect::<Vec<_>>();
        provided.sort_by_key(|capability| capability.registry_index());
        let mut provided = provided.iter().map(|capability| capability.as_str().to_string()).collect::<Vec<_>>();
        if !matches!(&declared_identity, IdentityPolicy::None) {
            provided.push(identity_condition(&declared_identity));
        }
        let mut entailed = entailment.entailed.iter().map(|capability| capability.as_str().to_string()).collect::<Vec<_>>();
        let mut missing = entailment.missing.iter().map(|capability| capability.as_str().to_string()).collect::<Vec<_>>();
        if operation.requires_identity_preservation() {
            if identity_matches {
                entailed.push("identity-preservation".to_string());
            } else {
                missing.push(requested_identity.map_or_else(|| "identity(...)".to_string(), identity_condition));
            }
        }
        Err(CompileError::new(
            format!(
                "capability check rejected for operation '{}' on type '{}': required [{}]; provided [{}]; entailed [{}]; missing [{}]; capability-set version {}; entailment version {}",
                operation.as_str(),
                type_name,
                required.join(", "),
                provided.join(", "),
                entailed.join(", "),
                missing.join(", "),
                Capability::REGISTRY_VERSION,
                CapabilityOperation::ENTAILMENT_VERSION
            ),
            span,
        ))
    }

    /// Bare consumption is a declared capability. Reading a Cell never needs
    /// it, so a resource that only grants `store` cannot be retired by `consume`.
    pub(super) fn require_consume_capability(&self, ty: &Type, operation: &str, span: Span) -> Result<()> {
        let Some(type_name) = Self::base_type_name(ty) else { return Ok(()) };
        let Some(capabilities) = self.resolve_capabilities(type_name) else { return Ok(()) };
        if capabilities.contains(&Capability::Consume) {
            return Ok(());
        }
        let mut provided = capabilities.iter().copied().collect::<Vec<_>>();
        provided.sort_by_key(|capability| capability.registry_index());
        let provided = provided.iter().map(|capability| capability.as_str().to_string()).collect::<Vec<_>>().join(", ");
        Err(CompileError::new(
            format!(
                "{operation} rejected for type '{}': missing capability 'consume'; provided [{provided}]; capability-set version {}",
                type_name,
                Capability::REGISTRY_VERSION
            ),
            span,
        ))
    }

    /// A destruction policy names the identity or quantity the runtime scan
    /// reasons about. Both must exist on the value being retired, and a
    /// field identity must be the one the resource declares.
    pub(super) fn validate_destruction_policy(&self, ty: &Type, policy: &DestructionPolicy, span: Span) -> Result<()> {
        let type_name =
            Self::base_type_name(ty).ok_or_else(|| CompileError::new("destroy requires a named Cell-backed value", span))?;
        let field_type = |field: &str| self.resolve_named_type_fields(type_name).and_then(|fields| fields.get(field).cloned());
        match policy {
            DestructionPolicy::SingletonType => Ok(()),
            // The absence scan is keyed by CKB TYPE_ID; any other request names
            // an identity the scan never looks at.
            DestructionPolicy::Unique { identity } if identity != "ckb_type_id" => Err(CompileError::new(
                format!("destroy_unique identity must be ckb_type_id for type '{type_name}', found '{identity}'"),
                span,
            )),
            DestructionPolicy::Unique { .. } => Ok(()),
            DestructionPolicy::Instance { identity_field } => {
                let Some(field_ty) = field_type(identity_field) else {
                    return Err(CompileError::new(
                        format!("destroy_instance identity_field '{identity_field}' does not exist on type '{type_name}'"),
                        span,
                    ));
                };
                if !self.payload_type_runtime_width(&field_ty, &mut HashSet::new()).is_some_and(|width| width > 0) {
                    return Err(CompileError::new(
                        format!("destroy_instance identity_field '{type_name}.{identity_field}' has no fixed layout to compare"),
                        span,
                    ));
                }
                if let IdentityPolicy::Field(declared) = self.resolve_identity_policy(type_name).unwrap_or_default()
                    && declared != *identity_field
                {
                    return Err(CompileError::new(
                        format!("type '{type_name}' declares identity by field '{declared}'; destroy_instance must name that field"),
                        span,
                    ));
                }
                Ok(())
            }
            // Only the field and its type are checked here. The backend rejects
            // quantity burns until it can prove the amount delta.
            DestructionPolicy::BurnAmount { field } => {
                let Some(field_ty) = field_type(field) else {
                    return Err(CompileError::new(format!("burn_amount field '{field}' does not exist on type '{type_name}'"), span));
                };
                if !self.is_numeric_type(&field_ty) {
                    return Err(CompileError::new(
                        format!("burn_amount field '{type_name}.{field}' must be a numeric amount, found {}", type_repr(&field_ty)),
                        span,
                    ));
                }
                Ok(())
            }
        }
    }

    pub(super) fn is_linear_type(&self, ty: &Type) -> bool {
        self.collection_owner(ty).is_some() || self.is_linear_type_with_seen(ty, &mut HashSet::new())
    }

    pub(super) fn is_linear_type_with_seen(&self, ty: &Type, visiting: &mut HashSet<String>) -> bool {
        if ty.opening_value_type().is_some() {
            return true;
        }
        if parse_bounded_collection_type(ty).is_some_and(|collection| collection.kind == BoundedCollectionKind::CellSet) {
            return true;
        }
        match ty {
            Type::Array(inner, _) => self.is_linear_type_with_seen(inner, visiting),
            Type::Tuple(items) => items.iter().any(|item| self.is_linear_type_with_seen(item, visiting)),
            Type::Named(name) => {
                if !crate::type_walk::step() {
                    return false;
                }
                let base_name = name.as_str();
                if self.linear_types.contains(base_name)
                    || self
                        .resolver
                        .zip(self.current_module.as_ref())
                        .is_some_and(|(resolver, module)| resolver.type_is_linear(module, base_name))
                {
                    return true;
                }
                if !visiting.insert(name.clone()) {
                    return false;
                }
                let linear_struct = self
                    .resolve_named_type_fields(name)
                    .is_some_and(|fields| fields.values().any(|field| self.is_linear_type_with_seen(field, visiting)));
                let linear_enum = self
                    .resolve_enum_variant_fields(name)
                    .is_some_and(|variants| variants.values().flatten().any(|field| self.is_linear_type_with_seen(field, visiting)));
                visiting.remove(name);
                linear_struct || linear_enum
            }
            _ => false,
        }
    }
}
