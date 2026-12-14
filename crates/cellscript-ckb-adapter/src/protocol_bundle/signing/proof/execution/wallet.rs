// SPDX-License-Identifier: MIT
//! Bind the generated wallet's independently held policy to a local
//! preflight. Export only commitments. Never import authority from JSON.
use super::{ProofAuthority, ProofPreflight, ProofSession};
use crate::signing::{canonical_hash, cpc::secp_wallet_plan, hash_hex, lock_at, Frame, Mode, Read, SealField, SigningPlan};
use anyhow::{ensure, Context, Result};
use ckb_types::{core::ScriptHashType, prelude::*};
use serde::Serialize;

#[derive(Debug, Serialize)]
struct RouteBinding {
    session: String,
    layout: String,
}

/// Authenticate this entire record through the trusted preflight channel.
/// The selected plan, proof responses and private keys are not part of it.
#[derive(Debug, Serialize)]
pub struct ProofWalletBinding {
    profile: &'static str,
    proposal: String,
    input_output: String,
    input_data: String,
    policy: String,
    wallet: String,
    common_request: String,
    routes: Vec<RouteBinding>,
}

impl<A: ProofAuthority> ProofSession<'_, A> {
    /// Bind an ordered policy whose i-th hash covers the raw transaction
    /// followed by each of the i earlier encoded seals. A shorter route
    /// leaves an untouched zero suffix in the dedicated extra Lock.
    pub fn wallet_binding(&self, preflight: &ProofPreflight<'_>) -> Result<ProofWalletBinding> {
        ensure!(self.selected.is_none(), "wallet binding requires a fresh proof session");
        ensure!(self.ready()?.as_slice() == std::slice::from_ref(&preflight.request), "stale proof preflight");
        let tx = self.unsigned();
        let [input] = self.active().cells else { anyhow::bail!("expected one resolved policy input") };
        let script = input.output.type_().to_opt().context("missing policy Type")?;
        ensure!(
            &script == preflight.deployment.script && script.hash_type() == ScriptHashType::Data2.into(),
            "expected the admitted Data2 Type"
        );
        let lock = input.output.lock();
        let wallet = secp_wallet_plan(tx, lock.calc_script_hash().unpack())?;
        let (args, extra) = lock_at(tx, 1)?;
        ensure!(
            args.input_type().is_none() && args.output_type().is_none() && extra.iter().all(|&b| b == 0),
            "expected a dedicated zero-filled proof Lock"
        );
        let raw_length = u32::try_from(tx.data().raw().as_slice().len())?;
        let mut routes = Vec::with_capacity(self.routes.len());
        ensure!(preflight.routes.len() == self.routes.len(), "changed proof alternatives");
        for (index, (route, calls)) in self.routes.iter().zip(&preflight.routes).enumerate() {
            preflight.deployment.validate_route(route, calls)?;
            ensure!(calls[0].member.encoding == preflight.routes[0][0].member.encoding, "different common proof encoding");
            let (last, writers) = route.writers().split_last().context("missing wallet writer")?;
            ensure!(
                writers.len() == calls.len()
                    && last.transcript == wallet
                    && last.seal.field == (SealField::Lock {})
                    && last.seal.slot == 0
                    && last.seal.offset == 0
                    && last.seal.placeholder == 65
                    && last.seal.minimum == 65
                    && last.seal.maximum == 65,
                "expected a final standard wallet writer"
            );
            let mut layout = Vec::with_capacity(calls.len());
            let mut offset = 0u32;
            for (i, (writer, call)) in writers.iter().zip(calls).enumerate() {
                let seal = &writer.seal;
                ensure!(seal.field == (SealField::Lock {}) && seal.slot == 1 && seal.offset == offset, "noncontiguous proof seals");
                offset = offset.checked_add(seal.placeholder).context("proof reservation overflow")?;
                ensure!(route.steps[i].predecessors.iter().copied().eq(0..i), "expected ordered proof dependencies");
                let SigningPlan::Packed(plan) = &writer.transcript else { anyhow::bail!("expected a packed Type message") };
                let Mode::Blake2b256 { personalization } = &plan.mode else { anyhow::bail!("expected a proof hash") };
                let Some((Read::Packed { span, frame: Frame::Raw }, prior)) = plan.reads.split_first() else {
                    anyhow::bail!("missing raw transaction in proof message")
                };
                ensure!(
                    span.offset == 12
                        && span.length == raw_length
                        && prior.len() == i
                        && prior
                            .iter()
                            .enumerate()
                            .all(|(j, read)| matches!(read, Read::Seal { writer, frame: Frame::Raw } if *writer == j)),
                    "proof message must cover the raw transaction and the ordered seal prefix"
                );
                layout.push((call.site, &call.member, seal.placeholder, personalization, &plan.prefix, &plan.suffix));
            }
            ensure!(offset as usize <= extra.len(), "proof reservations exceed Lock");
            routes.push(RouteBinding {
                session: self.route_ids[index].clone(),
                layout: canonical_hash("cellscript-proof-wallet-layout-v1", &layout)?,
            });
        }
        Ok(ProofWalletBinding {
            profile: "cellscript-proof-wallet-v1",
            proposal: hash_hex(tx.data().as_slice()),
            input_output: hash_hex(input.output.as_slice()),
            input_data: hash_hex(&input.data),
            policy: hash_hex(script.as_slice()),
            wallet: hash_hex(lock.as_slice()),
            common_request: preflight.request.commitment()?,
            routes,
        })
    }
}
