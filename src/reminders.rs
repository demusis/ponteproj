//! Once-a-day reminder of what is late or due: a Windows notification with
//! counts only (never titles: it shows over other windows and on the lock
//! screen), and the same summary as an in-app notice when the window is seen.
//!
//! The decision (`Reminders::tick`) is pure and works on dates, never on
//! elapsed time, so clock changes and midnight are handled. The Win32 part
//! lives in `windows_ui`; this file only calls its three small functions.
use crate::storage::Store;
use anyhow::Result;
use chrono::{DateTime, Duration, Local, NaiveDate, NaiveTime};

/// Name of the small local file, next to `aparencia.txt`. It holds on/off,
/// the time and the last day notified: nothing from the library.
const FILE_NAME: &str = "lembretes.txt";
/// After start-up the library has a moment to load before the first reading.
const START_DELAY_SECONDS: i64 = 60;
/// The library is read at most this often while a reminder is still possible.
const READ_INTERVAL_SECONDS: i64 = 60;
/// A last day further than this in the future is taken as a wrong clock that
/// was corrected, not as a reason to stay silent.
const FUTURE_TOLERANCE_DAYS: i64 = 2;

/// What is due, with the same rules as the "Hoje" area.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// Open tasks whose deadline has passed.
    pub late_tasks: usize,
    /// Open tasks due today.
    pub today_tasks: usize,
    /// Open atendimentos whose deadline is today or past.
    pub due_attendances: usize,
    /// Reserved or in-use resources whose time touches today.
    pub resource_reservations: usize,
    /// Resources in use and past their expected return.
    pub overdue_returns: usize,
    /// Open tasks whose reminder date is today or past, not already counted
    /// as late or due today.
    pub reminders: usize,
    pub follow_ups: usize,
    pub risks: usize,
}

impl Counts {
    pub fn total(&self) -> usize {
        self.late_tasks
            + self.today_tasks
            + self.due_attendances
            + self.resource_reservations
            + self.overdue_returns
            + self.reminders
            + self.follow_ups
            + self.risks
    }

    /// Reads the library once. Rules of `app/today.rs` (`split_tasks`,
    /// `due_attendances`) and of the "Para começar" view of the tasks.
    pub fn from_store(store: &Store, today: NaiveDate) -> Result<Counts> {
        Self::from_store_at(store, today, &crate::resources::now_moment())
    }

    /// Like [`Counts::from_store`] with the moment ("AAAA-MM-DDTHH:MM") that
    /// decides what is overdue given by the caller.
    pub fn from_store_at(store: &Store, today: NaiveDate, now: &str) -> Result<Counts> {
        let today_date = today;
        let today = today.format("%Y-%m-%d").to_string();
        let mut counts = Counts::default();
        let tasks = store.list_tasks()?;
        counts.risks = crate::risk::deliveries_at_risk(&tasks, today_date).len();
        for task in tasks {
            let open = task.completed_at.is_none() && task.status != "concluida";
            let mut counted = false;
            if open && !task.due_date.is_empty() {
                match task.due_date.as_str().cmp(today.as_str()) {
                    std::cmp::Ordering::Less => {
                        counts.late_tasks += 1;
                        counted = true;
                    }
                    std::cmp::Ordering::Equal => {
                        counts.today_tasks += 1;
                        counted = true;
                    }
                    std::cmp::Ordering::Greater => {}
                }
            }
            if !counted
                && task.status != "concluida"
                && !task.reminder_date.is_empty()
                && task.reminder_date.as_str() <= today.as_str()
            {
                counts.reminders += 1;
            }
        }
        let attendances = store.list_saiop_attendances_active()?;
        counts.follow_ups = crate::saiop::follow_ups_due_today(
            &attendances,
            today_date,
            crate::saiop::DEFAULT_FOLLOW_UP_QUIET_DAYS,
        )
        .len();
        counts.due_attendances = attendances
            .iter()
            .filter(|a| {
                a.is_open() && !a.due_date.is_empty() && a.due_date.as_str() <= today.as_str()
            })
            .count();
        let day = crate::resources::day_counts(&store.list_resource_uses()?, today_date, now);
        counts.resource_reservations = day.reservations_today;
        counts.overdue_returns = day.overdue;
        Ok(counts)
    }

    /// "3 tarefas atrasadas, 2 para hoje e 1 atendimento com prazo."
    pub fn summary(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        if self.late_tasks > 0 {
            parts.push(plural(
                self.late_tasks,
                "tarefa atrasada",
                "tarefas atrasadas",
            ));
        }
        if self.today_tasks > 0 {
            if self.late_tasks > 0 {
                parts.push(format!("{} para hoje", self.today_tasks));
            } else {
                parts.push(plural(
                    self.today_tasks,
                    "tarefa para hoje",
                    "tarefas para hoje",
                ));
            }
        }
        if self.due_attendances > 0 {
            parts.push(plural(
                self.due_attendances,
                "atendimento com prazo",
                "atendimentos com prazo",
            ));
        }
        if self.resource_reservations > 0 {
            parts.push(plural(
                self.resource_reservations,
                "reserva de recurso hoje",
                "reservas de recursos hoje",
            ));
        }
        if self.overdue_returns > 0 {
            parts.push(plural(
                self.overdue_returns,
                "devolução atrasada",
                "devoluções atrasadas",
            ));
        }
        if self.reminders > 0 {
            parts.push(plural(self.reminders, "lembrete", "lembretes"));
        }
        if self.follow_ups > 0 {
            parts.push(plural(
                self.follow_ups,
                "cobrança para hoje",
                "cobranças para hoje",
            ));
        }
        if self.risks > 0 {
            parts.push(plural(self.risks, "entrega em risco", "entregas em risco"));
        }
        let text = match parts.len() {
            0 => return "Nada vence hoje.".to_owned(),
            1 => parts.remove(0),
            _ => {
                let last = parts.pop().unwrap_or_default();
                format!("{} e {last}", parts.join(", "))
            }
        };
        format!("{text}.")
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// The person's choices and the last day notified.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReminderSettings {
    pub enabled: bool,
    pub hour: u32,
    pub minute: u32,
    pub last_day: Option<NaiveDate>,
}

impl Default for ReminderSettings {
    fn default() -> Self {
        Self {
            enabled: true,
            hour: 9,
            minute: 0,
            last_day: None,
        }
    }
}

impl ReminderSettings {
    /// Lines `lembrar sim|nao`, `hora HH:MM`, `ultimo AAAA-MM-DD`. Anything
    /// unreadable keeps the default; unknown lines are ignored.
    pub fn parse(text: &str) -> Self {
        let mut settings = Self::default();
        for line in text.lines() {
            let mut words = line.split_whitespace();
            let (Some(key), Some(value)) = (words.next(), words.next()) else {
                continue;
            };
            match key {
                "lembrar" => settings.enabled = value != "nao",
                "hora" => {
                    if let Some((h, m)) = value.split_once(':') {
                        if let (Ok(h), Ok(m)) = (h.parse::<u32>(), m.parse::<u32>()) {
                            if h < 24 && m < 60 {
                                settings.hour = h;
                                settings.minute = m;
                            }
                        }
                    }
                }
                "ultimo" => {
                    settings.last_day = NaiveDate::parse_from_str(value, "%Y-%m-%d").ok();
                }
                _ => {}
            }
        }
        settings
    }

    pub fn to_text(&self) -> String {
        let mut text = format!(
            "lembrar {}\nhora {:02}:{:02}\n",
            if self.enabled { "sim" } else { "nao" },
            self.hour,
            self.minute
        );
        if let Some(day) = self.last_day {
            text.push_str(&format!("ultimo {}\n", day.format("%Y-%m-%d")));
        }
        text
    }

    fn path() -> Option<std::path::PathBuf> {
        state_dir().map(|dir| dir.join(FILE_NAME))
    }

    /// Unreadable or missing file: the defaults, never an error.
    pub fn load() -> Self {
        Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    /// Replaces the file whole (never a truncated one); the caller decides
    /// whether the person hears about a failure.
    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("a pasta local do Ponte não está disponível")?;
        crate::atomic_file::write_atomic(&path, self.to_text().as_bytes())
            .map_err(|error| error.to_string())
    }

    fn time(&self) -> NaiveTime {
        NaiveTime::from_hms_opt(self.hour, self.minute, 0).unwrap_or_default()
    }
}

/// What to show: the title and the sentence of the notification.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fire {
    pub title: String,
    pub text: String,
    pub counts: Counts,
}

impl Fire {
    fn new(counts: Counts) -> Self {
        Self {
            title: "Prazos de hoje no Ponte".to_owned(),
            text: counts.summary(),
            counts,
        }
    }
}

/// The state machine and the hand-off to the window.
#[derive(Default)]
pub struct Reminders {
    individual: IndividualReminders,
    settings: ReminderSettings,
    /// When the first check of this run happened (the start-up delay).
    first_seen: Option<DateTime<Local>>,
    /// The last time the library was read for a decision.
    last_read: Option<DateTime<Local>>,
    /// The day already decided in this run (also when nothing was due).
    checked_day: Option<NaiveDate>,
    notice: Option<String>,
    /// Why the last change the person made could not be saved; shown through
    /// `take_notice` the next time the window is in front.
    save_error: Option<String>,
    open_today: bool,
    focused: bool,
    wired: bool,
}

impl Reminders {
    /// With the saved choices; the person's file is read once, here.
    pub fn load() -> Self {
        let mut reminders = Self::default();
        reminders.settings = ReminderSettings::load();
        reminders.individual = IndividualReminders::load();
        reminders
    }

    pub fn enabled(&self) -> bool {
        self.settings.enabled
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        if self.settings.enabled != enabled {
            self.settings.enabled = enabled;
            let saved = self.settings.save();
            self.remember_save_error("os lembretes", saved);
        }
    }

    /// Keeps the reason of a failed save (the person's change stays in effect
    /// in this run) so `take_notice` can tell them.
    fn remember_save_error(&mut self, what: &str, saved: Result<(), String>) {
        if let Err(error) = saved {
            self.save_error = Some(format!(
                "Não foi possível salvar {what}: {error}. A alteração vale só até fechar o Ponte."
            ));
        }
    }

    fn save_individual(&mut self) {
        let saved = self.individual.save();
        self.remember_save_error("os avisos individuais", saved);
    }

    pub fn time(&self) -> (u32, u32) {
        (self.settings.hour, self.settings.minute)
    }

    pub fn set_time(&mut self, hour: u32, minute: u32) {
        if hour < 24 && minute < 60 && (hour, minute) != self.time() {
            self.settings.hour = hour;
            self.settings.minute = minute;
            let saved = self.settings.save();
            self.remember_save_error("o horário dos lembretes", saved);
        }
    }

    /// Whether a reminder is still possible now: on, the hour reached, not
    /// notified (nor decided) today, start-up delay over.
    fn is_candidate(&self, now: DateTime<Local>) -> bool {
        if !self.settings.enabled {
            return false;
        }
        let today = now.date_naive();
        if self.checked_day == Some(today) {
            return false;
        }
        if let Some(last) = self.settings.last_day {
            // Today or later (a clock set back): already done. A day far in
            // the future is a wrong clock that was fixed: ignore it.
            if last >= today && last <= today + Duration::days(FUTURE_TOLERANCE_DAYS) {
                return false;
            }
        }
        if now.time() < self.settings.time() {
            return false;
        }
        match self.first_seen {
            Some(first) => now >= first + Duration::seconds(START_DELAY_SECONDS),
            None => true,
        }
    }

    /// Cheap: `true` when the caller should read the library and call `tick`.
    /// At most once a minute, and only when a reminder is still possible.
    pub fn wants_counts(&mut self, now: DateTime<Local>) -> bool {
        if self.first_seen.is_none_or(|first| now < first) {
            // First call, or the clock went back: start the delay again.
            self.first_seen = Some(now);
        }
        if !self.is_candidate(now) {
            return false;
        }
        if let Some(last) = self.last_read {
            if now >= last && now - last < Duration::seconds(READ_INTERVAL_SECONDS) {
                return false;
            }
        }
        self.last_read = Some(now);
        true
    }

    /// Decides whether to fire now. Marks the day as decided (and as notified
    /// when it fires); nothing due means no reminder for the rest of the day.
    pub fn tick(&mut self, now: DateTime<Local>, counts: Counts) -> Option<Fire> {
        if !self.is_candidate(now) {
            return None;
        }
        let today = now.date_naive();
        self.checked_day = Some(today);
        if counts.total() == 0 {
            return None;
        }
        self.settings.last_day = Some(today);
        Some(Fire::new(counts))
    }

    /// Once per frame. Cheap: reads the library only when `wants_counts` says
    /// so; otherwise it only polls two flags.
    pub fn update(&mut self, ctx: &eframe::egui::Context, store: &Store) {
        if !self.wired {
            self.wired = true;
            let wake = ctx.clone();
            crate::windows_ui::on_notification_click(move || wake.request_repaint());
        }
        self.focused = ctx.input(|i| i.focused);
        if crate::windows_ui::take_notification_click() {
            self.open_today = true;
        }
        let now = Local::now();
        if !self.settings.enabled {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
            return;
        }
        let (fired, missed) = self.individual.update(store, now.naive_local());
        if self.settings.enabled && missed > 0 && !self.focused {
            crate::windows_ui::show_notification(
                "Lembrete do Ponte",
                &missed_summary(missed).unwrap(),
            );
        }
        if !self.settings.enabled {
            ctx.request_repaint_after(std::time::Duration::from_secs(30));
            return;
        }
        if fired {
            let text = "Há tarefas com aviso agendado. Abra Hoje para conferir ou adiar.";
            if !self.focused {
                crate::windows_ui::show_notification("Lembrete do Ponte", text);
            }
            self.notice = Some(text.to_owned());
        }
        if self.wants_counts(now) {
            // On a read error, try again in a minute.
            if let Ok(counts) = Counts::from_store(store, now.date_naive()) {
                if let Some(fire) = self.tick(now, counts) {
                    let _ = self.settings.save(); // routine bookkeeping: best effort
                    self.deliver(&fire, false);
                }
            }
        }
        // The window may be minimised and idle: look again in a while.
        ctx.request_repaint_after(std::time::Duration::from_secs(30));
    }

    /// The Windows toast (not when the person is looking at Ponte already)
    /// and, always, the in-app notice for the next time the window is seen.
    fn deliver(&mut self, fire: &Fire, force_toast: bool) {
        if force_toast || !self.focused {
            let shown = crate::windows_ui::show_notification(&fire.title, &fire.text);
            if force_toast && !shown {
                self.notice = Some("Não foi possível mostrar o aviso do Windows.".to_owned());
            }
        }
        if !force_toast {
            self.notice = Some(fire.text.clone());
        }
    }

    /// "Mostrar um aviso de teste": sample counts, always as a Windows toast.
    pub fn test_notification(&mut self) {
        let sample = Counts {
            late_tasks: 3,
            today_tasks: 2,
            due_attendances: 1,
            resource_reservations: 2,
            overdue_returns: 1,
            reminders: 0,
            ..Counts::default()
        };
        // It must not read as a real count of what is due.
        let mut fire = Fire::new(sample);
        fire.title = "Aviso de teste do Ponte".to_owned();
        fire.text = format!("É assim que o lembrete aparece. Exemplo: {}", fire.text);
        self.deliver(&fire, true);
    }

    /// `true` once after the person clicked the notification or its icon: the
    /// app should bring its window forward on "Hoje".
    pub fn take_open_today(&mut self) -> bool {
        std::mem::take(&mut self.open_today)
    }

    pub fn individual_tasks(&self) -> Vec<String> {
        self.individual.state.active.keys().cloned().collect()
    }

    pub fn missed_individual(&self) -> Vec<(String, String, chrono::NaiveDateTime)> {
        self.individual
            .state
            .missed
            .iter()
            .map(|(key, item)| (key.clone(), item.uid.clone(), item.moment))
            .collect()
    }

    pub fn missed_overflow(&self) -> usize {
        self.individual.state.missed_overflow
    }

    pub fn dismiss_missed_overflow(&mut self) {
        self.individual.state.missed_overflow = 0;
        self.save_individual();
    }

    pub fn dismiss_missed(&mut self, key: &str) {
        self.individual.state.missed.remove(key);
        self.save_individual();
    }

    pub fn dismiss_individual(&mut self, id: &str) {
        self.individual.state.active.remove(id);
        self.save_individual();
    }

    pub fn snooze_individual(&mut self, id: &str) {
        self.individual.state.active.remove(id);
        self.individual.state.snoozed.insert(
            id.to_owned(),
            (Local::now().naive_local() + Duration::minutes(10)).to_string(),
        );
        self.save_individual();
    }

    /// The summary to show with the app's own notice, only while the window is
    /// in front (a notice would expire unseen otherwise).
    pub fn take_notice(&mut self) -> Option<String> {
        if self.focused {
            self.save_error.take().or_else(|| self.notice.take())
        } else {
            None
        }
    }

    /// Removes the notification-area icon. Also done when dropped.
    pub fn shutdown(&mut self) {
        crate::windows_ui::shutdown_notifications();
    }
}

impl Drop for Reminders {
    fn drop(&mut self) {
        crate::windows_ui::shutdown_notifications();
    }
}

const MISSED_LIMIT: usize = 100;

/// Where the reminder files live (tests point it at a temporary folder).
fn state_dir() -> Option<std::path::PathBuf> {
    #[cfg(test)]
    if let Some(dir) = TEST_DIR.with(|d| d.borrow().clone()) {
        return Some(dir);
    }
    crate::paths::data_dir().ok()
}

#[cfg(test)]
thread_local! {
    static TEST_DIR: std::cell::RefCell<Option<std::path::PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

fn missed_summary(count: usize) -> Option<String> {
    if count == 0 {
        return None;
    }
    let noun = if count == 1 {
        "aviso de tarefa passou"
    } else {
        "avisos de tarefas passaram"
    };
    Some(format!(
        "{count} {noun} com o Ponte fechado. Abra Hoje para conferir."
    ))
}

#[derive(serde::Serialize, serde::Deserialize)]
struct MissedReminder {
    uid: String,
    moment: chrono::NaiveDateTime,
}

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct IndividualState {
    delivered: std::collections::BTreeMap<String, String>,
    active: std::collections::BTreeMap<String, String>,
    snoozed: std::collections::BTreeMap<String, String>,
    missed: std::collections::BTreeMap<String, MissedReminder>,
    last_checked: Option<chrono::NaiveDateTime>,
    missed_overflow: usize,
}

#[derive(Default)]
struct IndividualReminders {
    state: IndividualState,
    last_check: Option<chrono::NaiveDateTime>,
}

/// No title or document text in a system notification. The local delivery
/// ledger is encrypted and separate from synchronized task data.
impl IndividualReminders {
    fn path() -> Option<std::path::PathBuf> {
        state_dir().map(|p| p.join("avisos-individuais.bin"))
    }
    fn load() -> Self {
        let state = Self::path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| crate::protection::unseal(&bytes).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        Self {
            state,
            last_check: None,
        }
    }
    /// Replaces the ledger whole: an interrupted write must not leave a
    /// truncated file that would load as empty.
    fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("a pasta local do Ponte não está disponível")?;
        let bytes = serde_json::to_vec(&self.state).map_err(|error| error.to_string())?;
        let bytes = crate::protection::seal(&bytes).map_err(|error| error.to_string())?;
        crate::atomic_file::write_atomic(&path, &bytes).map_err(|error| error.to_string())
    }
    fn update(&mut self, store: &Store, now: chrono::NaiveDateTime) -> (bool, usize) {
        if self
            .last_check
            .is_some_and(|last| now >= last && now - last < Duration::seconds(30))
        {
            return (false, 0);
        }
        let Ok(tasks) = store.list_tasks() else {
            return (false, 0);
        };
        self.last_check = Some(now);
        let missed = self.collect_missed(&tasks, now);
        let fired = self.decide(&tasks, now);
        // Routine bookkeeping, not a change the person made: best effort.
        let _ = self.save();
        (fired, missed)
    }

    fn collect_missed(
        &mut self,
        tasks: &[crate::tasks::Task],
        now: chrono::NaiveDateTime,
    ) -> usize {
        let open: std::collections::BTreeSet<_> = tasks
            .iter()
            .filter(|t| !t.is_done())
            .map(|t| t.uid.as_str())
            .collect();
        self.state
            .missed
            .retain(|_, item| open.contains(item.uid.as_str()));
        let previous = self.state.last_checked.replace(now);
        let Some(previous) = previous else {
            return 0;
        };
        if previous > now {
            return 0;
        }
        let cutoff = now - Duration::minutes(5);
        let start = (previous - Duration::minutes(5)).max(now - Duration::days(7));
        let mut candidates = Vec::new();
        for task in tasks.iter().filter(|t| !t.is_done()) {
            let Some(anchor) = reminder_anchor(task) else {
                continue;
            };
            for offset in &task.reminder_offsets_minutes {
                let moment = anchor - Duration::minutes(i64::from(*offset));
                let key = format!("{}|{}|{}", task.uid, anchor, offset);
                if moment >= start && moment < cutoff && !self.state.delivered.contains_key(&key) {
                    candidates.push((moment, key, task.uid.clone()));
                }
            }
        }
        candidates.sort();
        let mut added = 0;
        for (moment, key, uid) in candidates {
            if self.state.delivered.contains_key(&key) {
                continue;
            }
            self.state.delivered.insert(key.clone(), now.to_string());
            if self.state.missed.len() < MISSED_LIMIT {
                self.state
                    .missed
                    .insert(key, MissedReminder { uid, moment });
            } else {
                self.state.missed_overflow += 1;
            }
            added += 1;
        }
        added
    }
    fn decide(&mut self, tasks: &[crate::tasks::Task], now: chrono::NaiveDateTime) -> bool {
        let open: std::collections::BTreeSet<_> = tasks
            .iter()
            .filter(|t| !t.is_done())
            .map(|t| t.uid.clone())
            .collect();
        self.state.active.retain(|id, _| open.contains(id));
        self.state.snoozed.retain(|id, _| open.contains(id));
        let oldest = (now - Duration::days(370)).to_string();
        self.state.delivered.retain(|_, at| *at >= oldest);
        let mut fired = false;
        for task in tasks.iter().filter(|t| !t.is_done()) {
            if let Some(at) = self.state.snoozed.get(&task.uid).cloned() {
                if at <= now.to_string() {
                    self.state.snoozed.remove(&task.uid);
                    self.state.active.insert(task.uid.clone(), now.to_string());
                    fired = true;
                }
            }
            let Some(anchor) = reminder_anchor(task) else {
                continue;
            };
            for offset in &task.reminder_offsets_minutes {
                let trigger = anchor - Duration::minutes(i64::from(*offset));
                let key = format!("{}|{}|{}", task.uid, anchor, offset);
                if now >= trigger
                    && now <= trigger + Duration::minutes(5)
                    && !self.state.delivered.contains_key(&key)
                {
                    self.state.delivered.insert(key, now.to_string());
                    self.state.active.insert(task.uid.clone(), now.to_string());
                    fired = true;
                }
            }
        }
        fired
    }
}

fn reminder_anchor(task: &crate::tasks::Task) -> Option<chrono::NaiveDateTime> {
    if !task.scheduled_start.is_empty() {
        crate::resources::parse_moment(&task.scheduled_start).ok()
    } else {
        NaiveDate::parse_from_str(&task.due_date, "%Y-%m-%d")
            .ok()?
            .and_hms_opt(9, 0, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeZone, Timelike};

    #[test]
    fn individual_reminder_survives_restart_and_local_id_changes() {
        let mut task = crate::tasks::Task::standalone();
        task.id = 1;
        task.scheduled_start = "2026-11-18T10:00".into();
        task.scheduled_end = "2026-11-18T11:00".into();
        task.reminder_offsets_minutes = vec![15];
        let now = crate::resources::parse_moment("2026-11-18T09:45").unwrap();
        let mut engine = IndividualReminders::default();
        assert!(!engine.decide(&[task.clone()], now - Duration::minutes(1)));
        assert!(engine.decide(&[task.clone()], now));
        let serialized = serde_json::to_vec(&engine.state).unwrap();
        let mut restored = IndividualReminders {
            state: serde_json::from_slice(&serialized).unwrap(),
            last_check: None,
        };
        task.id = 100;
        assert!(!restored.decide(&[task.clone()], now + Duration::minutes(1)));
        task.status = "concluida".into();
        assert!(!restored.decide(&[task], now + Duration::minutes(2)));
        assert!(restored.state.active.is_empty());
    }

    #[test]
    fn a_moment_missed_by_more_than_five_minutes_is_not_shown_late() {
        let mut task = crate::tasks::Task::standalone();
        task.scheduled_start = "2026-11-18T10:00".into();
        task.reminder_offsets_minutes = vec![15];
        let anchor = crate::resources::parse_moment("2026-11-18T10:00").unwrap();
        // The app was closed from 09:30 until after the start: nothing shows.
        let mut late = IndividualReminders::default();
        assert!(!late.decide(&[task.clone()], anchor + Duration::minutes(6)));
        assert!(late.state.active.is_empty() && late.state.delivered.is_empty());
        // Opened within five minutes of the reminder: it still shows, once.
        let mut inside = IndividualReminders::default();
        assert!(inside.decide(&[task.clone()], anchor - Duration::minutes(10)));
        assert!(!inside.decide(&[task], anchor - Duration::minutes(10)));
    }

    #[test]
    fn due_only_reminder_uses_nine_and_snooze_fires_once() {
        let mut task = crate::tasks::Task::standalone();
        task.due_date = "2026-11-18".into();
        let now = crate::resources::parse_moment("2026-11-18T09:00").unwrap();
        assert_eq!(reminder_anchor(&task), Some(now));
        let mut engine = IndividualReminders::default();
        engine
            .state
            .snoozed
            .insert(task.uid.clone(), (now + Duration::minutes(10)).to_string());
        assert!(!engine.decide(&[task.clone()], now));
        assert!(engine.decide(&[task.clone()], now + Duration::minutes(10)));
        assert!(!engine.decide(&[task], now + Duration::minutes(11)));
    }

    #[test]
    fn missed_window_first_run_cap_dismissal_and_restart() {
        let now = crate::resources::parse_moment("2026-11-18T12:00").unwrap();
        let mut task = crate::tasks::Task::standalone();
        task.scheduled_start = "2026-11-18T10:00".into();
        task.reminder_offsets_minutes = vec![0];
        let mut engine = IndividualReminders::default();
        assert_eq!(engine.collect_missed(&[task.clone()], now), 0);
        engine.state.last_checked = Some(now - Duration::days(20));
        assert_eq!(engine.collect_missed(&[task.clone()], now), 1);
        let key = engine.state.missed.keys().next().unwrap().clone();
        let bytes = serde_json::to_vec(&engine.state).unwrap();
        let mut restored = IndividualReminders {
            state: serde_json::from_slice(&bytes).unwrap(),
            last_check: None,
        };
        assert!(restored.state.missed.contains_key(&key));
        restored.state.missed.remove(&key);
        restored.state.last_checked = Some(now - Duration::days(1));
        assert_eq!(restored.collect_missed(&[task.clone()], now), 0);
        let bytes = serde_json::to_vec(&restored.state).unwrap();
        let mut restored = IndividualReminders {
            state: serde_json::from_slice(&bytes).unwrap(),
            last_check: None,
        };
        restored.state.last_checked = Some(now - Duration::days(1));
        assert_eq!(restored.collect_missed(&[task.clone()], now), 0);
        let mut old = task.clone();
        old.uid = "old".into();
        old.scheduled_start = "2026-11-10T10:00".into();
        let mut done = task.clone();
        done.uid = "done".into();
        done.status = "concluida".into();
        restored.state.last_checked = Some(now - Duration::days(20));
        assert_eq!(restored.collect_missed(&[old, done], now), 0);
    }

    #[test]
    fn missed_count_is_capped_and_summary_is_single_generic_message() {
        let now = crate::resources::parse_moment("2026-11-18T12:00").unwrap();
        let mut task = crate::tasks::Task::standalone();
        task.scheduled_start = "2026-11-18T10:00".into();
        task.reminder_offsets_minutes = (0..150).collect();
        let mut engine = IndividualReminders::default();
        engine.state.last_checked = Some(now - Duration::days(1));
        let count = engine.collect_missed(&[task.clone()], now);
        assert_eq!(count, 150);
        assert_eq!(engine.state.missed_overflow, 50);
        assert_eq!(engine.state.delivered.len(), 150);
        assert_eq!(engine.state.missed.len(), MISSED_LIMIT);
        assert!(missed_summary(count).unwrap().contains("Abra Hoje"));
        assert!(missed_summary(0).is_none());
        task.status = "concluida".into();
        engine.collect_missed(&[task], now);
        assert!(engine.state.missed.is_empty());
    }

    fn at(day: u32, hour: u32, minute: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(2026, 6, day, hour, minute, 0)
            .single()
            .expect("a valid local time")
    }

    fn due() -> Counts {
        Counts {
            late_tasks: 3,
            today_tasks: 2,
            due_attendances: 1,
            resource_reservations: 0,
            overdue_returns: 0,
            reminders: 0,
            ..Counts::default()
        }
    }

    #[test]
    fn the_summary_reads_naturally() {
        assert_eq!(
            due().summary(),
            "3 tarefas atrasadas, 2 para hoje e 1 atendimento com prazo."
        );
        let resources = Counts {
            resource_reservations: 2,
            overdue_returns: 1,
            ..due()
        };
        assert_eq!(
            resources.summary(),
            "3 tarefas atrasadas, 2 para hoje, 1 atendimento com prazo, 2 reservas de recursos hoje e 1 devolução atrasada."
        );
        assert_eq!(resources.total(), 9);
        let single = Counts {
            resource_reservations: 1,
            ..Counts::default()
        };
        assert_eq!(single.summary(), "1 reserva de recurso hoje.");
        assert_eq!(single.total(), 1);
        let late = Counts {
            overdue_returns: 3,
            ..Counts::default()
        };
        assert_eq!(late.summary(), "3 devoluções atrasadas.");
        let one = Counts {
            late_tasks: 1,
            ..Counts::default()
        };
        assert_eq!(one.summary(), "1 tarefa atrasada.");
        let today = Counts {
            today_tasks: 1,
            reminders: 2,
            ..Counts::default()
        };
        assert_eq!(today.summary(), "1 tarefa para hoje e 2 lembretes.");
        let many = Counts {
            today_tasks: 4,
            due_attendances: 2,
            reminders: 1,
            ..Counts::default()
        };
        assert_eq!(
            many.summary(),
            "4 tarefas para hoje, 2 atendimentos com prazo e 1 lembrete."
        );
        let extra = Counts {
            follow_ups: 3,
            risks: 2,
            ..Counts::default()
        };
        assert_eq!(
            extra.summary(),
            "3 cobranças para hoje e 2 entregas em risco."
        );
        assert_eq!(extra.total(), 5);
        assert_eq!(
            Counts {
                follow_ups: 1,
                ..Counts::default()
            }
            .summary(),
            "1 cobrança para hoje."
        );
        assert_eq!(
            Counts {
                risks: 1,
                ..Counts::default()
            }
            .summary(),
            "1 entrega em risco."
        );
        assert_eq!(Counts::default().summary(), "Nada vence hoje.");
    }

    #[test]
    fn nothing_before_the_hour_then_once_at_or_after_it() {
        let mut r = Reminders::default();
        assert!(r.tick(at(10, 8, 59), due()).is_none());
        let fire = r.tick(at(10, 9, 0), due()).expect("fires at the hour");
        assert_eq!(fire.text, due().summary());
        assert!(r.tick(at(10, 9, 1), due()).is_none());
        assert!(r.tick(at(10, 18, 0), due()).is_none());
        assert_eq!(r.settings.last_day, Some(at(10, 9, 0).date_naive()));
    }

    #[test]
    fn fires_late_when_the_program_starts_after_the_hour_and_again_next_day() {
        let mut r = Reminders::default();
        assert!(r.tick(at(10, 14, 30), due()).is_some());
        assert!(r.tick(at(11, 8, 0), due()).is_none());
        assert!(r.tick(at(11, 9, 0), due()).is_some());
        // Midnight while running: still only once for the new date.
        assert!(r.tick(at(12, 0, 5), due()).is_none());
        assert!(r.tick(at(12, 9, 0), due()).is_some());
    }

    #[test]
    fn off_or_nothing_due_stays_silent() {
        let mut off = Reminders::default();
        off.settings.enabled = false;
        assert!(off.tick(at(10, 10, 0), due()).is_none());
        let mut empty = Reminders::default();
        assert!(empty.tick(at(10, 10, 0), Counts::default()).is_none());
        // Decided for the day: a later change does not nag.
        assert!(empty.tick(at(10, 15, 0), due()).is_none());
        assert!(empty.settings.last_day.is_none());
        assert!(empty.tick(at(11, 10, 0), due()).is_some());
    }

    #[test]
    fn a_clock_set_back_never_repeats_a_day() {
        let mut r = Reminders::default();
        assert!(r.tick(at(10, 9, 30), due()).is_some());
        assert!(r.tick(at(10, 9, 10), due()).is_none());
        assert!(r.tick(at(9, 12, 0), due()).is_none());
    }

    #[test]
    fn a_wrong_far_future_day_does_not_silence_forever() {
        let mut r = Reminders::default();
        r.settings.last_day = Some(at(10, 0, 0).date_naive() + Duration::days(300));
        assert!(r.tick(at(10, 10, 0), due()).is_some());
    }

    #[test]
    fn the_library_is_read_at_most_once_a_minute_and_after_start_up() {
        let mut r = Reminders::default();
        // First call after the hour: the start-up delay has not passed.
        assert!(!r.wants_counts(at(10, 9, 0)));
        let t = at(10, 9, 0) + Duration::seconds(61);
        assert!(r.wants_counts(t));
        assert!(!r.wants_counts(t + Duration::seconds(5)));
        assert!(r.wants_counts(t + Duration::seconds(61)));
        // Once decided for the day, no more readings.
        assert!(r.tick(t + Duration::seconds(61), due()).is_some());
        assert!(!r.wants_counts(t + Duration::seconds(300)));
        // Before the hour nothing is read either.
        let mut early = Reminders::default();
        assert!(!early.wants_counts(at(10, 7, 0)));
        assert!(!early.wants_counts(at(10, 7, 5)));
    }

    #[test]
    fn the_settings_file_round_trips_and_bad_files_give_defaults() {
        let settings = ReminderSettings {
            enabled: false,
            hour: 7,
            minute: 30,
            last_day: Some(NaiveDate::from_ymd_opt(2026, 6, 10).expect("a valid date")),
        };
        assert_eq!(ReminderSettings::parse(&settings.to_text()), settings);
        assert_eq!(ReminderSettings::parse(""), ReminderSettings::default());
        assert_eq!(
            ReminderSettings::parse("lixo\nhora 25:99\nultimo ontem\n\u{0}\u{0}"),
            ReminderSettings::default()
        );
        assert_eq!(ReminderSettings::default().time().hour(), 9);
    }

    #[test]
    fn counts_follow_the_rules_of_the_today_area() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let mut store = Store::open(&dir.path().join("ponte.sqlite3")).expect("a library");
        let today = NaiveDate::from_ymd_opt(2026, 6, 10).expect("a valid date");
        assert_eq!(
            Counts::from_store(&store, today).expect("counts"),
            Counts::default()
        );
        let mut add = |due: &str, reminder: &str, status: &str| {
            let mut task = crate::tasks::Task::blank(None);
            task.title = "Tarefa de teste".into();
            task.due_date = due.into();
            task.reminder_date = reminder.into();
            task.status = status.into();
            store.save_task(&task).expect("saved");
        };
        add("2026-06-01", "", "pendente"); // late
        add("2026-06-09", "2026-06-01", "pendente"); // late, counted once
        add("2026-06-10", "", "aguardando"); // today
        add("2026-06-30", "2026-06-10", "pendente"); // reminder only
        add("2026-06-30", "2026-06-11", "pendente"); // reminder in the future
        add("", "", "pendente"); // no date at all
        add("2026-06-01", "2026-06-01", "concluida"); // done
        assert_eq!(
            Counts::from_store(&store, today).expect("counts"),
            Counts {
                late_tasks: 2,
                today_tasks: 1,
                due_attendances: 0,
                resource_reservations: 0,
                overdue_returns: 0,
                reminders: 1,
                ..Counts::default()
            }
        );
    }

    #[test]
    fn resources_are_counted_without_names() {
        let dir = tempfile::tempdir().expect("a temporary folder");
        let mut store = Store::open(&dir.path().join("ponte.sqlite3")).expect("a library");
        let today = NaiveDate::from_ymd_opt(2026, 6, 10).expect("a valid date");
        let now = "2026-06-10T10:00";
        let room = store
            .save_resource(
                &crate::resources::Resource {
                    name: "Auditório".into(),
                    kind: "sala".into(),
                    quantity: 5,
                    ..Default::default()
                },
                None,
            )
            .expect("resource");
        let mut add = |status: crate::resources::UseStatus, start: &str, end: &str| {
            let item = crate::resources::ResourceUse {
                resource_uid: room.clone(),
                quantity: 1,
                who: "Servidor A".into(),
                start: start.into(),
                end: end.into(),
                status,
                ..Default::default()
            };
            store.save_resource_use(&item, None).expect("use");
        };
        use crate::resources::UseStatus::{Cancelled, InUse, Reserved};
        add(Reserved, "2026-06-10T14:00", "2026-06-10T16:00"); // today
        add(Reserved, "2026-06-09T09:00", "2026-06-11T09:00"); // spans today
        add(Reserved, "2026-06-12T09:00", "2026-06-12T10:00"); // later
        add(InUse, "2026-06-08T09:00", "2026-06-09T09:00"); // overdue
        add(Cancelled, "2026-06-10T09:00", "2026-06-10T10:00"); // nothing
        let counts = Counts::from_store_at(&store, today, now).expect("counts");
        assert_eq!(counts.overdue_returns, 1);
        // The overdue use is still out, so it touches today as well.
        assert_eq!(counts.resource_reservations, 3);
        assert_eq!(counts.total(), 4);
        assert!(!counts.summary().contains("Auditório"));
    }

    #[test]
    fn reminder_files_are_replaced_whole_and_failures_reach_the_person() {
        let dir = tempfile::tempdir().unwrap();
        TEST_DIR.with(|d| *d.borrow_mut() = Some(dir.path().to_path_buf()));

        // Settings: written atomically, round-trips, leaves no temporary file.
        let mut reminders = Reminders::default();
        reminders.settings.enabled = true;
        reminders.set_enabled(false);
        assert!(reminders.save_error.is_none());
        assert!(!ReminderSettings::load().enabled);
        // Snooze keeps the ledger readable.
        reminders
            .individual
            .state
            .active
            .insert("a".into(), "x".into());
        reminders.snooze_individual("a");
        assert!(reminders.save_error.is_none());
        assert!(IndividualReminders::load().state.snoozed.contains_key("a"));
        let names: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.iter().all(|n| !n.ends_with(".tmp")), "{names:?}");

        // A destination that cannot be replaced is reported, not discarded.
        let blocked = tempfile::tempdir().unwrap();
        std::fs::create_dir(blocked.path().join(FILE_NAME)).unwrap();
        std::fs::create_dir(blocked.path().join("avisos-individuais.bin")).unwrap();
        TEST_DIR.with(|d| *d.borrow_mut() = Some(blocked.path().to_path_buf()));
        reminders.focused = true;
        reminders.set_enabled(true);
        let notice = reminders.take_notice().expect("the failure is shown");
        assert!(notice.contains("Não foi possível salvar"), "{notice}");
        assert!(reminders.take_notice().is_none());
        reminders
            .individual
            .state
            .active
            .insert("b".into(), "x".into());
        reminders.dismiss_individual("b");
        assert!(reminders
            .take_notice()
            .is_some_and(|n| n.contains("avisos individuais")));

        TEST_DIR.with(|d| *d.borrow_mut() = None);
    }
}
