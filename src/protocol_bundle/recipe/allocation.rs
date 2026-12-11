//! Allocate a single ordered partition onto distinct Recipe output slots.

use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeUnitRequest {
    pub output: RecipeRole,
    pub exact_start: Option<u64>,
    pub units: Option<u64>,
}

#[derive(Clone, Debug, Serialize)]
pub struct RecipeUnitAllocation {
    pub output: RecipeRole,
    pub index: usize,
    pub start: u64,
    pub end: u64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "kebab-case")]
pub enum RecipeUnitAllocationOutcome {
    Compatible { allocations: Vec<RecipeUnitAllocation> },
    Unknown { outputs: Vec<RecipeRole> },
}

impl RecipePlan {
    /// Allocate consecutive nonempty half-open ranges over a single supply.
    /// An exact start must agree with the preceding allocations. Unknown
    /// quantities leave the partition unresolved.
    pub fn partition_units(&self, supply: u64, ceiling: u64, requests: &[RecipeUnitRequest]) -> Result<RecipeUnitAllocationOutcome> {
        if supply == 0 || supply > ceiling {
            return Err(CompileError::without_span(format!(
                "Recipe partition supply {supply} must be between 1 and ceiling {ceiling}"
            )));
        }
        let mut seen = BTreeSet::new();
        let mut unknown = Vec::new();
        let mut indexes = Vec::with_capacity(requests.len());
        for request in requests {
            let index = self.output_index(&request.output.action, &request.output.port)?;
            if !seen.insert(index) {
                return Err(CompileError::without_span(format!("Recipe partition repeats output {index}")));
            }
            if request.units.is_none() {
                unknown.push(request.output.clone());
            }
            indexes.push(index);
        }

        let mut minimum = 0u64;
        let mut next = Some(0);
        let mut allocations = Vec::with_capacity(requests.len());
        for (request, index) in requests.iter().zip(indexes) {
            if let Some(exact) = request.exact_start {
                if exact < minimum {
                    return Err(CompileError::without_span(format!(
                        "Recipe partition output {index} overlaps prior units at {exact}"
                    )));
                }
                if next.is_some_and(|next| exact > next) {
                    return Err(CompileError::without_span(format!(
                        "Recipe partition output {index} leaves unassigned units before {exact}"
                    )));
                }
                minimum = exact;
                next = Some(exact);
            }
            let units = request.units.unwrap_or(1);
            if units == 0 {
                return Err(CompileError::without_span(format!("Recipe partition output {index} requires positive units")));
            }
            let end = minimum
                .checked_add(units)
                .filter(|&end| end <= supply)
                .ok_or_else(|| CompileError::without_span(format!("Recipe partition output {index} exceeds supply {supply}")))?;
            if let (Some(start), Some(_)) = (next, request.units) {
                allocations.push(RecipeUnitAllocation { output: request.output.clone(), index, start, end });
                next = Some(end);
            } else {
                next = None;
            }
            minimum = end;
        }
        if next.is_some_and(|end| end != supply) {
            return Err(CompileError::without_span(format!("Recipe partition does not cover supply {supply}")));
        }
        if !unknown.is_empty() {
            return Ok(RecipeUnitAllocationOutcome::Unknown { outputs: unknown });
        }
        Ok(RecipeUnitAllocationOutcome::Compatible { allocations })
    }
}
