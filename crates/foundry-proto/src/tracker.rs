use serde::{Deserialize, Serialize};

use crate::ids::ConnectionId;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct TrackerPerson {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct TrackerScope {
    pub id: String,
    pub name: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
#[serde(tag = "whose", rename_all = "snake_case")]
pub enum Tickets {
    #[default]
    Me,
    People {
        #[serde(default)]
        people: Vec<TrackerPerson>,
    },
    Everyone,
    #[serde(other)]
    Unknown,
}

impl Tickets {
    pub fn is_me(&self) -> bool {
        *self == Self::Me
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(any(test, feature = "ts"), derive(ts_rs::TS))]
pub struct TrackerConnection {
    pub address: String,
    pub scope: TrackerScope,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<String>"))]
    pub prefix: String,
    pub id: ConnectionId,
    pub person: TrackerPerson,
    #[serde(default, skip_serializing_if = "Tickets::is_me")]
    #[cfg_attr(any(test, feature = "ts"), ts(optional, as = "Option<Tickets>"))]
    pub tickets: Tickets,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterAChange {
    GoOn,
    GiveUp,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackerFault {
    Scope,
    Prefix,
    Person,
    People,
    Tickets,
}

impl TrackerConnection {
    pub fn takes(&self, assigned: Option<&TrackerPerson>) -> bool {
        match (&self.tickets, assigned) {
            (Tickets::Me, Some(assigned)) => assigned.id == self.person.id,
            (Tickets::People { people }, Some(assigned)) => {
                people.iter().any(|person| person.id == assigned.id)
            }
            (Tickets::Everyone, _) => true,
            (Tickets::Me | Tickets::People { .. }, None) | (Tickets::Unknown, _) => false,
        }
    }

    pub fn assigned_after_a_claim<'a>(
        &'a self,
        assigned: Option<&'a TrackerPerson>,
    ) -> Option<&'a TrackerPerson> {
        assigned.or_else(|| (self.tickets == Tickets::Everyone).then_some(&self.person))
    }

    pub fn after_a_change(&self, assigned: Option<&TrackerPerson>) -> AfterAChange {
        if self.takes(assigned) {
            AfterAChange::GoOn
        } else {
            AfterAChange::GiveUp
        }
    }

    pub fn with_tickets(self, tickets: Tickets) -> Self {
        Self { tickets, ..self }
    }

    pub fn fault(&self) -> Option<TrackerFault> {
        let blank = |id: &str| id.trim().is_empty();
        if blank(&self.scope.id) {
            return Some(TrackerFault::Scope);
        }
        if !self.prefix.is_empty() && !is_key_prefix(&self.prefix) {
            return Some(TrackerFault::Prefix);
        }
        if blank(&self.person.id) {
            return Some(TrackerFault::Person);
        }
        match &self.tickets {
            Tickets::People { people } if people.iter().any(|person| blank(&person.id)) => {
                Some(TrackerFault::People)
            }
            Tickets::Unknown => Some(TrackerFault::Tickets),
            Tickets::Me | Tickets::People { .. } | Tickets::Everyone => None,
        }
    }
}

fn is_key_prefix(prefix: &str) -> bool {
    prefix.len() <= 10
        && prefix.starts_with(|first: char| first.is_ascii_uppercase())
        && prefix
            .chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
}

#[cfg(test)]
mod tests;
