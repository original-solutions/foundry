use std::collections::BTreeSet;

use foundry_proto::factory::{
    AccountRecord, AccountStatus, AgentHeld, FactorySettings, GatewayUrlSource, IdentityKey,
    MachineHeld, Provider, Target,
};
use foundry_proto::ids::MachineId;
use foundry_proto::settings::{CouncilSeat, SharedSettings};

use crate::factory::placing::{claude_code_reason, sandbox_reason};
use crate::factory::worker::FleetView;
use crate::sessions::account_choice;

pub fn ready_on(
    list: &[&CouncilSeat],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> BTreeSet<MachineId> {
    settings
        .machines
        .iter()
        .filter_map(|listed| {
            let machine = On {
                id: listed.id,
                held: view.held(Target::Machine(listed.id))?,
                accounts: view.accounts(),
                settings,
            };
            list.iter()
                .all(|entry| machine.takes(entry))
                .then_some(listed.id)
        })
        .collect()
}

pub fn can_answer(
    members: &[CouncilSeat],
    settings: &SharedSettings,
    view: &dyn FleetView,
) -> bool {
    let factory = settings.factory.clone().unwrap_or_default();
    let models: BTreeSet<_> = members
        .iter()
        .map(|member| asked_model(member, &factory))
        .collect();
    let members: Vec<_> = members.iter().collect();
    models.len() > 1 && !ready_on(&members, settings, view).is_empty()
}

fn asked_model(member: &CouncilSeat, factory: &FactorySettings) -> (Provider, String) {
    match member.resolved_agent() {
        Some((provider, model, _)) => (provider, model.to_owned()),
        None => (Provider::Claude, member.model_and_effort(factory).0),
    }
}

struct On<'a> {
    id: MachineId,
    held: &'a MachineHeld,
    accounts: &'a [AccountRecord],
    settings: &'a SharedSettings,
}

impl On<'_> {
    fn takes(&self, entry: &CouncilSeat) -> bool {
        let provider = entry
            .resolved_agent()
            .map_or(Provider::Claude, |(provider, ..)| provider);
        self.runs(provider)
            && match &entry.account {
                Some(identity) => self.is_signed_in(provider, identity),
                None => self.has_an_account(provider),
            }
    }

    fn runs(&self, provider: Provider) -> bool {
        sandbox_reason(self.held).is_none()
            && match provider {
                Provider::Claude => claude_code_reason(self.held).is_none(),
                _ => self
                    .held
                    .agents
                    .iter()
                    .find(|agent| agent.provider == provider)
                    .is_some_and(|agent| agent.seat.can || self.waits_on_grok_account(agent)),
            }
    }

    fn waits_on_grok_account(&self, agent: &AgentHeld) -> bool {
        if agent.provider != Provider::Grok {
            return false;
        }
        let Err((refusal, email)) =
            account_choice::grok_seat_account(self.accounts, self.settings, self.id)
        else {
            return false;
        };
        let machine = account_choice::machine_name(self.settings, self.id);
        agent.seat.why == Some(refusal.sentence(&email, &machine))
    }

    fn is_signed_in(&self, provider: Provider, identity: &IdentityKey) -> bool {
        self.usable(provider)
            .any(|record| record.identity == *identity)
    }

    fn has_an_account(&self, provider: Provider) -> bool {
        match provider {
            Provider::Antigravity => true,
            Provider::Grok => self.usable(provider).next().is_some(),
            Provider::Claude if self.has_a_gateway() => true,
            _ => account_choice::factory_candidate(self.accounts, self.settings, self.id, provider)
                .is_some_and(signed_in),
        }
    }

    fn has_a_gateway(&self) -> bool {
        self.held.gateway.as_ref().is_some_and(|gateway| {
            gateway.url != GatewayUrlSource::None && (gateway.key || gateway.management)
        })
    }

    fn usable(&self, provider: Provider) -> impl Iterator<Item = &AccountRecord> {
        account_choice::usable(self.accounts, self.settings, self.id, provider)
            .filter(|record| signed_in(record))
    }
}

fn signed_in(record: &AccountRecord) -> bool {
    matches!(record.status, AccountStatus::Ready | AccountStatus::AtLimit)
}

#[cfg(test)]
#[cfg(not(macos_check))]
mod tests;
