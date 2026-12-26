mod records;
pub use records::{AgentSeat, Dispatch, DispatchResult, SeatEvent, SeatId, SeatRecords, SeatWait};
mod submission;
pub use submission::{Submission, SubmissionAction};
mod transport;
pub use transport::stage_pointer;
mod turn;
pub use turn::TurnWatch;
mod local;
pub use local::LocalSeats;
mod brief;
mod executor;
#[cfg(test)]
mod executor_resume;
#[cfg(test)]
mod executor_wait;
mod run;
pub use executor::SeatExecutor;
mod side;
mod state;
pub use side::{DispatchId, SeatFuture, SeatSide};
mod side_local;

/// The code of a seat's error when the seat asks something, so that nothing
/// was sent to it.
pub const SEAT_ASKS: &str = "seat_asks";
