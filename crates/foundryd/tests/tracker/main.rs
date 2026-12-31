mod client;
mod fake;

use foundryd::factory::tracker::client::{Address, Client, Token};
use foundryd::factory::tracker::contract::ClaimAsk;
use foundryd::factory::tracker::contract::Ticket;
use foundryd::factory::tracker::fake::{Board, TOKEN};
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
