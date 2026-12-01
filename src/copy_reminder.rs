//! The reminder to make a portable copy (E3): a card in "Hoje" when the last
//! portable copy of this computer is older than [`REMIND_AFTER_DAYS`] days, or
//! was never made. The date is a local preference (a small file in the folder
//! of the library in use): nothing of it travels with the library.

use anyhow::Result;
use chrono::NaiveDate;
use std::path::Path;

/// The last portable copy is "old" after this many days.
pub const REMIND_AFTER_DAYS: i64 = 30;
/// "Lembrar depois" stays quiet for this many days.
pub const LATER_DAYS: i64 = 7;

/// What is kept: the day of the last portable copy and the day until which
/// the card stays quiet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub last_copy: Option<NaiveDate>,
    pub quiet_until: Option<NaiveDate>,
}

pub fn load(_data_dir: &Path) -> State {
    State::default()
}

/// A portable copy was made on `today`.
pub fn record_made(_data_dir: &Path, _today: NaiveDate) -> Result<()> {
    Ok(())
}

/// "Lembrar depois" on `today`.
pub fn remind_later(_data_dir: &Path, _today: NaiveDate) -> Result<()> {
    Ok(())
}

/// Whether the card shows on `today`. `has_content`: the library has
/// something worth a copy.
pub fn due(_state: &State, _today: NaiveDate, _has_content: bool) -> bool {
    false
}

/// The sentence of the card.
pub fn card_text(_state: &State, _today: NaiveDate) -> String {
    String::new()
}
