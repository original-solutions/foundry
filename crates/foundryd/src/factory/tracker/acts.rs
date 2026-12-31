use std::fmt;

use crate::factory::text::reason_line;

use super::contract::Person;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Act {
    Press { ticket: String },
    Edit { ticket: String },
    EditTitle { ticket: String },
    EditBody { ticket: String },
    Assign { ticket: String, to: Option<Person> },
    PressThenComment { ticket: String },
    CommentAsAnother { ticket: String },
    Release { ticket: String },
    WaitFor { ticket: String, blocker: String },
    Close { ticket: String },
}

pub const NOBODY: &str = "nobody";

pub trait Hands {
    fn ask(&mut self, act: &Act);
}

impl fmt::Display for Act {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Press { ticket } => write!(
                f,
                "Press Ready on {}. If it is Ready now, take that back first.",
                plain(ticket)
            ),
            Self::Edit { ticket } => write!(
                f,
                "Change both the title and the body of {}, and save it.",
                plain(ticket)
            ),
            Self::EditTitle { ticket } => write!(
                f,
                "Change only the title of {}, and save it.",
                plain(ticket)
            ),
            Self::EditBody { ticket } => {
                write!(f, "Change only the body of {}, and save it.", plain(ticket))
            }
            Self::Assign {
                ticket,
                to: Some(person),
            } => write!(
                f,
                "Assign {} to {} ({}).",
                plain(ticket),
                plain(&person.name),
                plain(&person.id)
            ),
            Self::Assign { ticket, to: None } => {
                write!(f, "Assign {} to nobody.", plain(ticket))
            }
            Self::PressThenComment { ticket } => write!(
                f,
                "Try to press Ready on {ticket}, which is claimed, so it should not let you. \
                 Then write any comment on {ticket}, as a person who may press Ready on it.",
                ticket = plain(ticket)
            ),
            Self::CommentAsAnother { ticket } => write!(
                f,
                "Write any comment on {}, as a person who may not press Ready on it and did not \
                 write the earlier comment. If everybody may press it, write the one word {NOBODY} \
                 as the comment.",
                plain(ticket)
            ),
            Self::Release { ticket } => write!(
                f,
                "Release Foundry's claim on {}, in the tracker.",
                plain(ticket)
            ),
            Self::WaitFor { ticket, blocker } => write!(
                f,
                "Make {} wait for {}, so that {} blocks it.",
                plain(ticket),
                plain(blocker),
                plain(blocker)
            ),
            Self::Close { ticket } => write!(f, "Close {}.", plain(ticket)),
        }
    }
}

pub fn plain(text: &str) -> String {
    const LONGEST: usize = 120;
    reason_line(text, LONGEST)
}
