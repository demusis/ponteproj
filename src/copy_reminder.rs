//! The reminder to make a portable copy (E3): a card in "Hoje" when the last
//! portable copy of this computer is older than [`REMIND_AFTER_DAYS`] days, or
//! was never made. The date is a local preference (a small file in the folder
//! of the library in use, like the other preferences of this computer):
//! nothing of it travels with the library or goes into a copy.

use anyhow::{Context, Result};
use chrono::{Duration, NaiveDate};
use std::path::Path;

/// The last portable copy is "old" after this many days.
pub const REMIND_AFTER_DAYS: i64 = 30;
/// "Lembrar depois" stays quiet for this many days.
pub const LATER_DAYS: i64 = 7;
/// A day further than this in the future is a clock that was corrected, not
/// a reason to stay quiet or to believe the date.
const FUTURE_TOLERANCE_DAYS: i64 = 2;

/// The small local file (nothing from the library is in it).
const FILE_NAME: &str = "copia-portatil.txt";
const DAY_FORMAT: &str = "%Y-%m-%d";

/// What is kept: the day of the last portable copy and the day until which
/// the card stays quiet.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    pub last_copy: Option<NaiveDate>,
    pub quiet_until: Option<NaiveDate>,
}

impl State {
    fn to_text(&self) -> String {
        let line = |key: &str, day: Option<NaiveDate>| {
            day.map(|d| format!("{key}={}\n", d.format(DAY_FORMAT)))
                .unwrap_or_default()
        };
        format!(
            "{}{}",
            line("ultima", self.last_copy),
            line("lembrar_depois_ate", self.quiet_until)
        )
    }

    fn from_text(text: &str) -> Self {
        let mut state = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let day = NaiveDate::parse_from_str(value.trim(), DAY_FORMAT).ok();
            match key.trim() {
                "ultima" => state.last_copy = day,
                "lembrar_depois_ate" => state.quiet_until = day,
                _ => {}
            }
        }
        state
    }
}

/// The state kept in `data_dir`; a file that is missing or cannot be read is
/// "never made".
pub fn load(data_dir: &Path) -> State {
    std::fs::read_to_string(data_dir.join(FILE_NAME))
        .map(|text| State::from_text(&text))
        .unwrap_or_default()
}

fn save(data_dir: &Path, state: &State) -> Result<()> {
    crate::atomic_file::write_atomic(&data_dir.join(FILE_NAME), state.to_text().as_bytes())
        .context("Não foi possível gravar a data da última cópia portátil.")
}

/// A portable copy was made on `today`.
pub fn record_made(data_dir: &Path, today: NaiveDate) -> Result<()> {
    save(
        data_dir,
        &State {
            last_copy: Some(today),
            quiet_until: None,
        },
    )
}

/// "Lembrar depois" on `today`: quiet for [`LATER_DAYS`] days. The date of the
/// last copy is kept.
pub fn remind_later(data_dir: &Path, today: NaiveDate) -> Result<()> {
    let mut state = load(data_dir);
    state.quiet_until = Some(today + Duration::days(LATER_DAYS));
    save(data_dir, &state)
}

/// How many days ago the last copy was, when the date can be believed.
fn days_since(state: &State, today: NaiveDate) -> Option<i64> {
    let last = state.last_copy?;
    (last <= today + Duration::days(FUTURE_TOLERANCE_DAYS)).then(|| (today - last).num_days())
}

/// Whether the card shows on `today`. `has_content`: the library has
/// something worth a copy (a new, empty library is not reminded).
pub fn due(state: &State, today: NaiveDate, has_content: bool) -> bool {
    if !has_content {
        return false;
    }
    let quiet = state
        .quiet_until
        .is_some_and(|until| today < until && until <= today + Duration::days(LATER_DAYS));
    if quiet {
        return false;
    }
    match state.last_copy {
        None => true,
        // A date that cannot be believed is not a reason to stay quiet.
        Some(_) => days_since(state, today).is_none_or(|days| days > REMIND_AFTER_DAYS),
    }
}

/// The sentence of the card.
pub fn card_text(state: &State, today: NaiveDate) -> String {
    const WHY: &str = "Ela abre em qualquer computador, com a senha que você escolhe, e protege contra a perda deste computador ou desta conta do Windows.";
    match (state.last_copy, days_since(state, today)) {
        // A date a day or two ahead (a clock that was set back): said as a
        // date, never as a negative number of days.
        (Some(last), Some(days)) if days <= 0 => format!(
            "A última cópia portátil foi feita em {}. {WHY}",
            last.format("%d/%m/%Y")
        ),
        (Some(last), Some(1)) => format!(
            "A última cópia portátil foi feita há 1 dia ({}). {WHY}",
            last.format("%d/%m/%Y")
        ),
        (Some(last), Some(days)) => format!(
            "A última cópia portátil foi feita há {days} dias ({}). {WHY}",
            last.format("%d/%m/%Y")
        ),
        _ => format!("Você ainda não fez uma cópia portátil deste acervo. {WHY}"),
    }
}

/// Whether the library holds anything a portable copy would carry: the same
/// inventory of what the copy takes (`Store::local_items_summary`: documents,
/// tasks, projects, resources, attendances, items of the Lixeira, settings…),
/// not what one screen happens to list.
pub fn has_content(store: &crate::storage::Store) -> bool {
    store
        .local_items_summary()
        .map(|held| held.is_some())
        .unwrap_or(true)
}

/// After a portable copy was made on `today`: writes the date, and answers
/// the warning to give the person when it could not be written (the reminder
/// would go on without a word otherwise).
pub fn after_export(data_dir: &Path, today: NaiveDate) -> Option<String> {
    record_made(data_dir, today).err().map(|error| {
        format!(
            "A cópia portátil foi gravada, mas o Ponte não conseguiu guardar a data dela ({error:#}); o lembrete de cópia portátil pode continuar aparecendo."
        )
    })
}
