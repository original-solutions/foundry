mod check;
mod client;
mod command;
mod fake;

use foundryd::factory::tracker::acts::Act;
use foundryd::factory::tracker::client::{Address, Client, Token};
use foundryd::factory::tracker::contract::ClaimAsk;
use foundryd::factory::tracker::contract::Ticket;
use foundryd::factory::tracker::fake::{ADA, Board, SAM, TOKEN};
use uuid::Uuid;

pub fn client(board: &Board) -> Client {
    Client::new(
        Address::for_test(board.address()).unwrap(),
        Token::parse(TOKEN).unwrap(),
        Uuid::new_v4(),
    )
}

pub fn ask(ticket: &Ticket) -> ClaimAsk {
    ClaimAsk {
        ready: ticket.ready_id().unwrap_or_default().to_owned(),
        revision: ticket.revision.clone(),
        assignee: ticket.assignee_id().map(str::to_owned),
    }
}

pub fn act_on(board: &Board, act: &Act) {
    match act {
        Act::Press { ticket } => {
            board.press(SAM, ticket).unwrap();
        }
        Act::Edit { ticket } => {
            let revision = board.ticket(ticket).unwrap().revision;
            let title = format!("Edited by a person after {revision}");
            let body = format!("A new body after {revision}");
            board.edit(ticket, &title, &body).unwrap();
        }
        Act::EditTitle { ticket } => {
            let now = board.ticket(ticket).unwrap();
            let title = format!("Retitled by a person after {}", now.revision);
            board.edit(ticket, &title, now.body.as_str()).unwrap();
        }
        Act::EditBody { ticket } => {
            let now = board.ticket(ticket).unwrap();
            let body = format!("Rewritten by a person after {}", now.revision);
            board.edit(ticket, now.title.as_str(), &body).unwrap();
        }
        Act::Assign { ticket, to } => {
            let to = to.as_ref().map(|person| person.id.as_str());
            board.assign(ticket, to).unwrap();
        }
        Act::PressThenComment { ticket } => {
            let _ = board.press(SAM, ticket);
            board.comment(SAM, ticket, "A person says so.").unwrap();
        }
        Act::CommentAsAnother { ticket } => {
            board
                .comment(ADA, ticket, "Another person says so.")
                .unwrap();
        }
        Act::Release { ticket } => board.release(SAM, ticket).unwrap(),
        Act::WaitFor { ticket, blocker } => board.wait_for(ticket, blocker).unwrap(),
        Act::Close { ticket } => board.close(ticket).unwrap(),
    }
}
