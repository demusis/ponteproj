//! The "Recursos" area: rooms, books and equipment, and their uses (a
//! booking or a loan with a start and an end date-time).
//!
//! Three views in tabs: what is happening now and next ("Agora e próximos"),
//! the month ("Calendário") and the register of resources ("Recursos"). The
//! ficha of a use or of a resource opens in a panel on the right, with its
//! buttons fixed in the footer, as in Atendimentos.
//!
//! The rules (clashes, quantities, statuses) live in `crate::resources`; this
//! file only draws and asks the library. "Now" is read once per frame and
//! handed down: no row calls the clock.
pub use crate::resources::{
    day_occupation, group_uses, period_text, query_matches, taken_now, Groups,
};
use crate::{
    doc_picker::DocumentPicker,
    resources::{
        self, day_counts, free_quantity, moment_date, moment_time, now_moment, parse_moment,
        strip_marker, Resource, ResourceStatus, ResourceUse, UseStatus,
    },
    storage::Store,
    tasks::Task,
    theme::{self, c, icon, S1, S2, S3, S4},
    widgets::{self, form_section, labeled, pick, pick_row, Tone},
};
use chrono::{Duration, NaiveDate};
use eframe::egui::{self, RichText};
use std::collections::BTreeMap;

/// Width of the side panel (the ficha).
const FICHA_WIDTH: f32 = 440.0;

/// What the person asked the app to open from a link of a use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ask {
    Document(i64),
    Attendance(i64),
    Task(i64),
}

/// What a new use is born linked to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UseLink {
    Document(i64),
    Attendance(i64),
    Task(i64),
}

/// What a panel of another area (atendimento, task) asks the app to do with
/// the uses of resources linked to it: the panel cannot navigate by itself.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UseRequest {
    /// Open this use (by uid) in Recursos.
    Open(String),
    /// Start a new use linked to the atendimento or task.
    Reserve(UseLink),
}

// ---------------------------------------------------------------------------
// Pure helpers (no window, no library)

/// The uses linked to `link`, in the order given.
pub fn uses_linked_to<'a>(uses: &'a [ResourceUse], link: &UseLink) -> Vec<&'a ResourceUse> {
    uses.iter()
        .filter(|item| match link {
            UseLink::Document(id) => item.document_id == Some(*id),
            UseLink::Attendance(id) => item.saiop_id == Some(*id),
            UseLink::Task(id) => item.task_id == Some(*id),
        })
        .collect()
}

/// A use as the other screens list it (ficha of a document, atendimento or
/// task, exported ficha). Never carries the notes of the use.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkedUse {
    pub uid: String,
    pub resource: String,
    pub who: String,
    pub sector: String,
    /// "10/11 14:00–16:00".
    pub period: String,
    /// The line from [`use_line`].
    pub text: String,
    pub tone: Tone,
    /// The situation as the person reads it ("Reservado", "Atrasado"...).
    pub label: String,
}

/// The uses linked to `link`, ready to list, from lists already read.
pub fn linked_uses_from(
    resources: &[Resource],
    uses: &[ResourceUse],
    link: &UseLink,
    now: &str,
) -> Vec<LinkedUse> {
    uses_linked_to(uses, link)
        .into_iter()
        .map(|item| {
            let name = resources
                .iter()
                .find(|r| r.uid == item.resource_uid)
                .map_or("Recurso removido", |r| r.name.as_str());
            let (text, tone, label) = use_line(name, item, now);
            LinkedUse {
                uid: item.uid.clone(),
                resource: name.to_owned(),
                who: item.who.clone(),
                sector: item.sector.clone(),
                period: period_text(&item.start, &item.end),
                text,
                tone,
                label,
            }
        })
        .collect()
}

/// The uses linked to `link`, read from the memoized lists of the library
/// (empty when they cannot be read). Call once per frame, not per row.
pub fn linked_uses(store: &Store, link: &UseLink) -> Vec<LinkedUse> {
    let Ok(uses) = store.list_resource_uses() else {
        return Vec::new();
    };
    if !uses.iter().any(|item| match link {
        UseLink::Document(id) => item.document_id == Some(*id),
        UseLink::Attendance(id) => item.saiop_id == Some(*id),
        UseLink::Task(id) => item.task_id == Some(*id),
    }) {
        return Vec::new();
    }
    let resources = store.list_resources().unwrap_or_default();
    linked_uses_from(&resources, &uses, link, &now_moment())
}

/// The pill of a use: the situation, "Atrasado" when the return is late.
fn status_pill(item: &ResourceUse, now: &str) -> (&'static str, Tone) {
    if item.overdue_at(now) {
        return ("Atrasado", Tone::Danger);
    }
    let tone = match item.status {
        UseStatus::Reserved => Tone::Info,
        UseStatus::InUse => Tone::Violet,
        UseStatus::Returned => Tone::Ok,
        UseStatus::Cancelled => Tone::Neutral,
    };
    (item.status.label(), tone)
}

/// The one-line summary of a use shown wherever it is listed: the text, the
/// tone of its situation and the situation as the person reads it
/// ("Reservado", "Em uso", "Devolvido", "Cancelado", or "Atrasado").
pub fn use_line(resource_name: &str, item: &ResourceUse, now: &str) -> (String, Tone, String) {
    let (label, tone) = status_pill(item, now);
    let who = item.who.trim();
    let text = if who.is_empty() {
        format!("{resource_name} · {}", period_text(&item.start, &item.end))
    } else {
        format!(
            "{resource_name} · {who} · {}",
            period_text(&item.start, &item.end)
        )
    };
    (text, tone, label.to_owned())
}

/// The next full half hour after `now`, and one hour later.
pub fn default_times(now: &str) -> (String, String) {
    let moment = parse_moment(now)
        .or_else(|_| parse_moment(&now_moment()))
        .unwrap_or_default();
    let ahead = 30 - i64::from(chrono::Timelike::minute(&moment)) % 30;
    let start = moment + Duration::minutes(ahead);
    (
        resources::format_moment(start),
        resources::format_moment(start + Duration::hours(1)),
    )
}

/// Default period for a new use on `day` (ISO): the next half hour when the
/// day is today, nine o'clock otherwise.
pub fn times_for_day(day: &str, now: &str) -> (String, String) {
    if moment_date(now) == day {
        let (start, end) = default_times(now);
        if moment_date(&start) == day {
            return (start, end);
        }
    }
    (format!("{day}T09:00"), format!("{day}T10:00"))
}

// ---------------------------------------------------------------------------
// Reservations proposed by an analysis

/// One word of a name or of a request, in the form used to compare them:
/// lowercase, without accents, and with the plural taken off.
struct MatchWord {
    folded: String,
    stem: String,
}

impl MatchWord {
    /// A word the comparison leans on: four letters or more and not one of
    /// the small words of the language.
    fn significant(&self) -> bool {
        const FILLER: [&str; 10] = [
            "de", "da", "do", "das", "dos", "para", "uma", "um", "o", "a",
        ];
        !FILLER.contains(&self.folded.as_str())
            && self.folded.chars().filter(|ch| ch.is_alphabetic()).count() >= 4
    }
}

/// "reuniões" and "reunião", "cadeiras" and "cadeira", "empilháveis" and
/// "empilhável" read the same.
fn plural_stem(word: &str) -> String {
    for (ending, replacement) in [
        ("oes", "ao"),
        ("aes", "ao"),
        ("ais", "al"),
        ("eis", "el"),
        ("ores", "or"),
        ("ares", "ar"),
    ] {
        if let Some(base) = word.strip_suffix(ending) {
            if !base.is_empty() {
                return format!("{base}{replacement}");
            }
        }
    }
    if word.chars().count() > 3 {
        if let Some(base) = word.strip_suffix('s') {
            return base.to_owned();
        }
    }
    word.to_owned()
}

fn match_words(text: &str) -> Vec<MatchWord> {
    fold_text(text)
        .split(|ch: char| !ch.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(|word| MatchWord {
            folded: word.to_owned(),
            stem: plural_stem(word),
        })
        .collect()
}

/// The active resources of the register whose name fits what a document
/// asks for. A resource fits when every word of its name is in the request,
/// or when every significant word of the request is in its name (accents,
/// capitals and the plural do not matter). The program decides this, never
/// the model: the register is not sent to it.
pub fn match_resources<'a>(what: &str, resources: &'a [Resource]) -> Vec<&'a Resource> {
    let asked = match_words(what);
    let significant: Vec<&MatchWord> = asked.iter().filter(|word| word.significant()).collect();
    resources
        .iter()
        .filter(|resource| resource.status == ResourceStatus::Active)
        .filter(|resource| {
            let name = match_words(&resource.name);
            if name.is_empty() {
                return false;
            }
            let name_in_request = name
                .iter()
                .all(|word| asked.iter().any(|other| other.stem == word.stem));
            let request_in_name = !significant.is_empty()
                && significant
                    .iter()
                    .all(|word| name.iter().any(|other| other.stem == word.stem));
            name_in_request || request_in_name
        })
        .collect()
}

/// What the program found out about a proposed reservation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Availability {
    /// One resource fits and it is free at that time.
    Free { resource: String },
    /// One resource fits and somebody holds it (the sentence says who).
    Busy { resource: String, sentence: String },
    /// One resource fits but the register has fewer than asked.
    TooMany { resource: String, has: u32 },
    /// One resource fits, but the document gives no starting time.
    NoTime { resource: String },
    /// More than one fits: the person chooses.
    Several(Vec<String>),
    /// Nothing in the register fits.
    NoMatch,
}

/// The result of [`check_reservation`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReservationCheck {
    pub availability: Availability,
    /// The resource to open the form with: only when exactly one fits.
    pub resource_uid: Option<String>,
    /// The document gave no end: the check assumed one hour.
    pub end_assumed: bool,
}

/// Looks the request up in the register and, with one resource and a
/// starting time, whether it is free then. `now` is the one clock reading
/// of the caller.
pub fn check_reservation(
    proposal: &crate::model::ReservationProposal,
    resources: &[Resource],
    uses: &[ResourceUse],
    now: &str,
) -> ReservationCheck {
    let matches = match_resources(&proposal.what, resources);
    let resource = match matches.as_slice() {
        [] => {
            return ReservationCheck {
                availability: Availability::NoMatch,
                resource_uid: None,
                end_assumed: false,
            }
        }
        [one] => *one,
        many => {
            return ReservationCheck {
                availability: Availability::Several(many.iter().map(|r| r.name.clone()).collect()),
                resource_uid: None,
                end_assumed: false,
            }
        }
    };
    let answer = |availability, end_assumed| ReservationCheck {
        availability,
        resource_uid: Some(resource.uid.clone()),
        end_assumed,
    };
    let name = resource.name.clone();
    if proposal.quantity > resource.quantity {
        return answer(
            Availability::TooMany {
                resource: name,
                has: resource.quantity,
            },
            false,
        );
    }
    let Some(start) = proposal.start.as_deref() else {
        return answer(Availability::NoTime { resource: name }, false);
    };
    let Ok(start_moment) = parse_moment(start) else {
        return answer(Availability::NoTime { resource: name }, false);
    };
    let (end, assumed) = match proposal
        .end
        .as_deref()
        .filter(|end| parse_moment(end).is_ok_and(|moment| moment > start_moment))
    {
        Some(end) => (end.to_owned(), false),
        None => (
            resources::format_moment(start_moment + Duration::hours(1)),
            true,
        ),
    };
    let free = free_quantity(resource, uses, start, &end, "", now);
    if free >= proposal.quantity {
        return answer(Availability::Free { resource: name }, assumed);
    }
    let candidate = ResourceUse {
        resource_uid: resource.uid.clone(),
        quantity: proposal.quantity,
        start: start.to_owned(),
        end,
        ..Default::default()
    };
    let clashing = resources::clashes(resource, uses, &candidate, now);
    answer(
        Availability::Busy {
            resource: name,
            sentence: resources::clash_sentence(resource, &clashing, now),
        },
        assumed,
    )
}

/// What the form of a prefilled use asks the person to look at again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeCheck {
    /// Start and end both come from the document.
    Given,
    /// The document gave the start only: the end is one hour later.
    EndAssumed,
    /// The document gave no usable time: the form's usual proposal.
    Assumed,
}

/// The use a reservation proposal pre-fills (never saved by this call): the
/// resource only when `resource_uid` is given (exactly one fits), the
/// document as link, the proposal's id, `who` as the "Eu" button would fill
/// it. Nothing is invented about the time except an end one hour after the
/// start, and that is flagged.
pub fn use_draft_from_proposal(
    proposal: &crate::model::ReservationProposal,
    document_id: i64,
    resource_uid: Option<&str>,
    who: &str,
    now: &str,
) -> (ResourceUse, TimeCheck) {
    let start = proposal
        .start
        .as_deref()
        .and_then(|start| parse_moment(start).ok());
    let (start_text, end_text, check) = match start {
        Some(start_moment) => {
            let end = proposal
                .end
                .as_deref()
                .filter(|end| parse_moment(end).is_ok_and(|moment| moment > start_moment));
            match end {
                Some(end) => (
                    resources::format_moment(start_moment),
                    end.to_owned(),
                    TimeCheck::Given,
                ),
                None => (
                    resources::format_moment(start_moment),
                    resources::format_moment(start_moment + Duration::hours(1)),
                    TimeCheck::EndAssumed,
                ),
            }
        }
        None => {
            let (start, end) = default_times(now);
            (start, end, TimeCheck::Assumed)
        }
    };
    let draft = ResourceUse {
        resource_uid: resource_uid.unwrap_or_default().to_owned(),
        quantity: proposal.quantity.max(1),
        who: who.to_owned(),
        purpose: proposal.purpose.trim().to_owned(),
        start: start_text,
        end: end_text,
        document_id: Some(document_id),
        proposal_id: proposal.id.clone(),
        ..Default::default()
    };
    (draft, check)
}

/// The filters of view 1.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Filters {
    pub query: String,
    pub status: Option<UseStatus>,
    /// ISO dates; the use must touch `[from, to]`.
    pub from: String,
    pub to: String,
    /// Uid of the resource ("" = any).
    pub resource: String,
}

impl Filters {
    pub fn active(&self) -> bool {
        self != &Self::default()
    }

    /// The filters that are not the search, named for the person.
    pub fn named(&self, resources: &[Resource]) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(status) = self.status {
            out.push(format!("situação {}", status.label().to_lowercase()));
        }
        if !self.from.is_empty() || !self.to.is_empty() {
            out.push("período escolhido".to_owned());
        }
        if let Some(r) = resources.iter().find(|r| r.uid == self.resource) {
            out.push(format!("recurso {}", r.name));
        }
        out
    }
}

/// Lowercase without the accents of Portuguese, for searching.
fn fold_text(text: &str) -> String {
    text.to_lowercase()
        .chars()
        .map(|ch| match ch {
            'á' | 'à' | 'â' | 'ã' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'õ' | 'ö' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            other => other,
        })
        .collect()
}

/// Whether a use passes the filters (the resource is its resource, if known).
pub fn use_matches(item: &ResourceUse, resource: Option<&Resource>, filters: &Filters) -> bool {
    if !filters.resource.is_empty() && item.resource_uid != filters.resource {
        return false;
    }
    if filters.status.is_some_and(|status| item.status != status) {
        return false;
    }
    let (first, last) = (moment_date(&item.start), moment_date(&item.end));
    if !filters.from.is_empty() && last.as_str() < filters.from.as_str() {
        return false;
    }
    if !filters.to.is_empty() && first.as_str() > filters.to.as_str() {
        return false;
    }
    query_matches(item, resource, &filters.query, "")
}

/// The uses on each day of `[first, last]`, cancelled ones left out; a use
/// that crosses days is on each of them. `resource` ("" = all) narrows them.
pub fn uses_by_day<'a>(
    uses: &'a [ResourceUse],
    resource: &str,
    first: NaiveDate,
    last: NaiveDate,
) -> BTreeMap<String, Vec<&'a ResourceUse>> {
    let mut days: BTreeMap<String, Vec<&ResourceUse>> = BTreeMap::new();
    for item in uses {
        if item.status == UseStatus::Cancelled
            || (!resource.is_empty() && item.resource_uid != resource)
        {
            continue;
        }
        let (Ok(start), Ok(end)) = (parse_moment(&item.start), parse_moment(&item.end)) else {
            continue;
        };
        let mut from = start.date();
        let mut to = end.date();
        // Ending at midnight sharp does not touch the day that begins there.
        if end.time() == chrono::NaiveTime::MIN && to > from {
            to -= Duration::days(1);
        }
        from = from.max(first);
        to = to.min(last);
        let mut day = from;
        while day <= to {
            days.entry(day.format("%Y-%m-%d").to_string())
                .or_default()
                .push(item);
            day += Duration::days(1);
        }
    }
    days
}

/// Joins a typed date (ISO or raw) and time into a moment; what cannot be
/// read stays visible so that saving refuses it.
fn join_moment(date: &str, time: &str) -> String {
    format!("{}T{}", date.trim(), time.trim())
}

/// The date and time fields of a use being edited, as typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct UseForm {
    start_date: String,
    start_time: String,
    end_date: String,
    end_time: String,
    returned_date: String,
    returned_time: String,
}

impl UseForm {
    fn from_use(item: &ResourceUse) -> Self {
        let returned = item.returned_at.as_deref().unwrap_or("");
        Self {
            start_date: moment_date(&item.start),
            start_time: moment_time(&item.start),
            end_date: moment_date(&item.end),
            end_time: moment_time(&item.end),
            returned_date: moment_date(returned),
            returned_time: moment_time(returned),
        }
    }

    /// Writes the typed times into the use.
    fn apply(&self, item: &mut ResourceUse) {
        item.start = join_moment(&self.start_date, &self.start_time);
        item.end = join_moment(&self.end_date, &self.end_time);
        if item.status == UseStatus::Returned {
            item.returned_at = Some(join_moment(&self.returned_date, &self.returned_time));
        }
    }
}

/// The message of the first thing wrong with the times, in words.
fn time_problem(item: &ResourceUse) -> Option<&'static str> {
    if parse_moment(item.start.trim()).is_err() {
        return Some("Informe a data e a hora de início, como 10/11/2026 14:30.");
    }
    if parse_moment(item.end.trim()).is_err() {
        return Some("Informe a data e a hora do fim previsto, como 10/11/2026 16:00.");
    }
    if item.status == UseStatus::Returned
        && item
            .returned_at
            .as_deref()
            .is_none_or(|at| parse_moment(at.trim()).is_err())
    {
        return Some("Informe a data e a hora da devolução, como 10/11/2026 16:00.");
    }
    None
}

// ---------------------------------------------------------------------------
// The panel

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum View {
    #[default]
    Now,
    Calendar,
    Register,
}

/// What the library is read for in one frame, with the "now" of that frame.
struct Data {
    now: String,
    today: NaiveDate,
    resources: Vec<Resource>,
    uses: Vec<ResourceUse>,
}

impl Data {
    fn resource(&self, uid: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.uid == uid)
    }

    fn name(&self, uid: &str) -> &str {
        self.resource(uid)
            .map(|r| r.name.as_str())
            .unwrap_or("Recurso não encontrado")
    }
}

/// The names of what the use in the ficha is linked to.
#[derive(Clone, Debug, Default)]
struct LinkNames {
    document: Option<String>,
    attendance: Option<String>,
    task: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PickKind {
    Attendance,
    Task,
}

/// A search field with the matching atendimentos or tasks under it.
#[derive(Default)]
struct LinkPicker {
    query: String,
    searched: String,
    results: Vec<(i64, String)>,
}

impl LinkPicker {
    fn clear(&mut self) {
        *self = Self::default();
    }

    fn run(&mut self, store: &Store, kind: PickKind) {
        self.searched = self.query.clone();
        self.results.clear();
        let query = fold_text(self.query.trim());
        if query.chars().count() < 2 {
            return;
        }
        let words: Vec<&str> = query.split_whitespace().collect();
        let all = |haystack: &str| {
            let haystack = fold_text(haystack);
            words.iter().all(|word| haystack.contains(word))
        };
        match kind {
            PickKind::Attendance => {
                for att in store.list_saiop_attendances_active().unwrap_or_default() {
                    if all(&format!(
                        "{} {} {}",
                        att.reference_raw, att.subject, att.assignee
                    )) {
                        self.results.push((att.id, attendance_name(&att)));
                    }
                    if self.results.len() >= 6 {
                        break;
                    }
                }
            }
            PickKind::Task => {
                for task in store.list_tasks().unwrap_or_default() {
                    if all(&task.title) {
                        self.results.push((task.id, task.title.clone()));
                    }
                    if self.results.len() >= 6 {
                        break;
                    }
                }
            }
        }
    }

    /// Draws the field and the matches; returns the one chosen.
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        store: &Store,
        kind: PickKind,
        hint: &str,
    ) -> Option<(i64, String)> {
        let p = c();
        let width = ui.available_width();
        widgets::search(ui, &mut self.query, hint, width);
        if self.query != self.searched {
            self.run(store, kind);
        }
        let typed = self.query.trim().chars().count();
        if typed >= 2 && self.results.is_empty() {
            widgets::small_muted(ui, format!("Nada encontrado para “{}”.", self.query.trim()));
            return None;
        }
        let mut chosen = None;
        if !self.results.is_empty() {
            egui::Frame::NONE
                .fill(p.surface)
                .stroke(egui::Stroke::new(1.0, p.outline))
                .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::same(4))
                .show(ui, |ui| {
                    ui.set_width((width - 10.0).max(60.0));
                    ui.spacing_mut().item_spacing.y = 2.0;
                    for (id, label) in &self.results {
                        let row = ui
                            .with_layout(
                                egui::Layout::top_down_justified(egui::Align::LEFT),
                                |ui| {
                                    ui.add(
                                        egui::Button::selectable(false, label.as_str())
                                            .truncate()
                                            .min_size(egui::vec2(0.0, 26.0)),
                                    )
                                },
                            )
                            .inner
                            .on_hover_text(label.as_str());
                        if row.clicked() {
                            chosen = Some((*id, label.clone()));
                        }
                    }
                });
        }
        if chosen.is_some() {
            self.clear();
        }
        chosen
    }
}

/// "Referência — assunto" of an atendimento, for naming it in a link.
fn attendance_name(att: &crate::saiop::SaiopAttendance) -> String {
    let reference = att.reference_raw.trim();
    let subject = att.subject.trim();
    match (reference.is_empty(), subject.is_empty()) {
        (false, false) => format!("{reference} — {subject}"),
        (false, true) => reference.to_owned(),
        (true, false) => subject.to_owned(),
        (true, true) => "Atendimento sem referência".to_owned(),
    }
}

/// What the footer of the ficha of a use asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum UseAction {
    Save,
    Reserve,
    StartNow,
    CancelReservation,
    Reopen,
    BeginReturn,
    ConfirmReturn,
    EndReturn,
    Extend,
    Revert,
    Close,
    Delete,
    CreateTask,
}

#[derive(Default)]
pub struct ResourcesPanel {
    view: View,
    filters: Filters,
    filters_open: bool,
    show_old: bool,
    cal_resource: String,
    cal_month: Option<(i32, u32)>,
    cal_day: String,
    /// The next frame scrolls the list of the chosen day into view.
    cal_scroll: bool,
    reg_query: String,
    hide_inactive: bool,
    // The ficha of a use.
    use_editor: Option<ResourceUse>,
    use_saved: Option<ResourceUse>,
    use_version: Option<i64>,
    form: UseForm,
    /// "Registrar devolução" was clicked: the time of the return is being
    /// confirmed.
    returning: bool,
    /// A task made for the return of a use (its uid, the task) that could not
    /// be linked nor taken back: the next "Criar tarefa de devolução" only
    /// retries the link, so there are never two.
    pending_task: Option<(String, i64)>,
    use_error: String,
    focus_end: bool,
    /// A use opened from a proposal with a time the person must look at
    /// again, and the times as they were (it goes away once one changes).
    time_check: Option<(TimeCheck, (String, String, String, String))>,
    focus_first: bool,
    confirm_delete_use: bool,
    doc_picker: DocumentPicker,
    attendance_picker: LinkPicker,
    task_picker: LinkPicker,
    link_names: LinkNames,
    // The ficha of a resource.
    res_editor: Option<Resource>,
    res_saved: Option<Resource>,
    res_version: Option<i64>,
    res_error: String,
    confirm_delete_res: bool,
    // Messages and requests to the app.
    message: String,
    error: bool,
    toast: Option<String>,
    changed: bool,
    ask: Option<Ask>,
    /// A use chosen in the list of a resource, to open once that ficha allows.
    pending_open_use: Option<String>,
    focus_search: bool,
    export_wanted: bool,
    #[cfg(feature = "shots")]
    shots_empty: bool,
    #[cfg(feature = "shots")]
    shots_scroll_links: bool,
}

impl ResourcesPanel {
    // -- what the app asks ---------------------------------------------------

    /// A use or a resource has changes that were not saved.
    pub fn dirty(&self) -> bool {
        // A return being typed ("Registrar devolução") is unsaved work too:
        // leaving would drop the time that was typed.
        self.use_editor != self.use_saved || self.res_editor != self.res_saved || self.returning
    }

    /// Ctrl+F: the next frame puts the keyboard in the search box.
    pub fn key_find(&mut self) {
        if self.view == View::Calendar {
            self.view = View::Now;
        }
        self.focus_search = true;
    }

    /// Ctrl+N: what the primary button of the view does. True when handled.
    pub fn key_new(&mut self, store: &Store) -> bool {
        if self.view == View::Register {
            self.new_resource();
        } else if let Err(why) = self.new_use(store, None, None, None) {
            self.set_notice(why, true);
        }
        true
    }

    /// Opens the same blank reservation as the panel's primary button.
    pub fn new_reservation(&mut self, store: &Store) {
        if let Err(why) = self.new_use(store, None, None, None) {
            self.set_notice(why, true);
        }
    }

    /// Ctrl+S: what "Salvar" does, with a ficha open and unsaved. True when
    /// a save was attempted.
    pub fn key_save(&mut self, store: &mut Store) -> bool {
        if self.use_editor.is_some() {
            let unsaved =
                self.use_editor.as_ref().is_some_and(|e| e.uid.is_empty()) || self.dirty();
            if !unsaved {
                return false;
            }
            let now = now_moment();
            self.save_use_as(store, &now, None);
            return true;
        }
        if self.res_editor.is_some() {
            let unsaved =
                self.res_editor.as_ref().is_some_and(|e| e.uid.is_empty()) || self.dirty();
            if !unsaved {
                return false;
            }
            self.save_resource(store, None);
            return true;
        }
        false
    }

    /// Esc: closes the ficha when it has no unsaved changes. True when
    /// something is open (even when it could not be closed).
    pub fn key_escape(&mut self) -> bool {
        if self.use_editor.is_some() || self.res_editor.is_some() {
            if !self.dirty() {
                self.close_ficha();
            }
            return true;
        }
        false
    }

    /// What the person asked to open from a link, once.
    pub fn take_ask(&mut self) -> Option<Ask> {
        self.ask.take()
    }

    /// A message for the app's floating notice, once.
    pub fn take_message(&mut self) -> Option<String> {
        self.toast.take()
    }

    /// The uid of the saved use open in the ficha, if any (for the way back
    /// from a document opened out of it).
    pub fn open_use_uid(&self) -> Option<String> {
        self.use_editor
            .as_ref()
            .map(|e| e.uid.clone())
            .filter(|uid| !uid.is_empty())
    }

    /// Something was saved or deleted: the app refreshes its counters.
    pub fn take_changed(&mut self) -> bool {
        std::mem::take(&mut self.changed)
    }

    /// Opens a use in the ficha, unless another edit is pending.
    pub fn focus_use(&mut self, store: &Store, uid: &str) -> Result<(), String> {
        let open = self.use_editor.as_ref().is_some_and(|e| e.uid == uid);
        if self.dirty() {
            return if open {
                Ok(())
            } else {
                Err(BLOCKED.to_owned())
            };
        }
        let list = store.list_resource_uses().map_err(|e| e.to_string())?;
        let item = list
            .into_iter()
            .find(|u| u.uid == uid)
            .ok_or_else(|| "Esse uso não foi encontrado.".to_owned())?;
        self.view = View::Now;
        self.load_use(store, item);
        Ok(())
    }

    /// Opens a resource in the ficha, unless another edit is pending.
    pub fn focus_resource(&mut self, store: &Store, uid: &str) -> Result<(), String> {
        let open = self.res_editor.as_ref().is_some_and(|e| e.uid == uid);
        if self.dirty() {
            return if open {
                Ok(())
            } else {
                Err(BLOCKED.to_owned())
            };
        }
        let list = store.list_resources().map_err(|e| e.to_string())?;
        let item = list
            .into_iter()
            .find(|r| r.uid == uid)
            .ok_or_else(|| "Esse recurso não foi encontrado.".to_owned())?;
        self.view = View::Register;
        self.load_resource(store, item);
        Ok(())
    }

    /// Opens a new use already linked to a document, an atendimento or a
    /// task (the "Reservar recurso…" buttons of the other screens).
    pub fn new_use_linked(&mut self, store: &Store, link: UseLink) -> Result<(), String> {
        self.new_use(store, None, None, Some(link))
    }

    /// Opens a new use filled in from a proposal of an analysis. Nothing is
    /// saved: the ficha holds it as unsaved work (leaving asks), `check` says
    /// which time the person must look at again.
    pub fn new_use_prefilled(
        &mut self,
        store: &Store,
        draft: ResourceUse,
        check: TimeCheck,
    ) -> Result<(), String> {
        if self.dirty() {
            return Err(BLOCKED.to_owned());
        }
        if self.view == View::Register {
            self.view = View::Now;
        }
        let blank = ResourceUse {
            start: draft.start.clone(),
            end: draft.end.clone(),
            document_id: draft.document_id,
            ..Default::default()
        };
        self.load_use(store, draft);
        // What the "Nova reserva" button would have opened: the proposal's
        // content is then a change that is not saved yet.
        self.use_saved = Some(blank);
        self.time_check = (check != TimeCheck::Given).then(|| {
            (
                check,
                (
                    self.form.start_date.clone(),
                    self.form.start_time.clone(),
                    self.form.end_date.clone(),
                    self.form.end_time.clone(),
                ),
            )
        });
        Ok(())
    }

    /// Opens a new resource of the register with its name typed (the
    /// "Cadastrar recurso…" of a proposal that matches nothing).
    pub fn new_resource_named(&mut self, name: &str) -> Result<(), String> {
        if self.dirty() {
            return Err(BLOCKED.to_owned());
        }
        self.new_resource();
        if let Some(editor) = self.res_editor.as_mut() {
            let mut letters = name.trim().chars();
            editor.name = letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default();
        }
        Ok(())
    }

    // -- opening and closing -------------------------------------------------

    fn set_notice(&mut self, text: impl Into<String>, error: bool) {
        self.message = text.into();
        self.error = error;
    }

    fn close_ficha(&mut self) {
        self.use_editor = None;
        self.use_saved = None;
        self.res_editor = None;
        self.res_saved = None;
        self.returning = false;
        self.use_error.clear();
        self.res_error.clear();
        self.time_check = None;
        self.confirm_delete_use = false;
        self.confirm_delete_res = false;
        self.doc_picker.clear();
        self.attendance_picker.clear();
        self.task_picker.clear();
    }

    fn load_use(&mut self, store: &Store, item: ResourceUse) {
        self.close_ficha();
        self.use_version = if item.uid.is_empty() {
            None
        } else {
            store.resource_use_version(&item.uid).ok()
        };
        self.form = UseForm::from_use(&item);
        self.refresh_link_names(store, &item);
        self.use_saved = Some(item.clone());
        self.use_editor = Some(item);
        self.focus_first = true;
    }

    fn load_resource(&mut self, store: &Store, item: Resource) {
        self.close_ficha();
        self.res_version = if item.uid.is_empty() {
            None
        } else {
            store.resource_version(&item.uid).ok()
        };
        self.res_saved = Some(item.clone());
        self.res_editor = Some(item);
        self.focus_first = true;
    }

    fn refresh_link_names(&mut self, store: &Store, item: &ResourceUse) {
        self.link_names = LinkNames {
            document: item.document_id.map(|id| {
                store
                    .list_documents("")
                    .ok()
                    .and_then(|docs| docs.into_iter().find(|d| d.id == id))
                    .map(|d| d.document_number)
                    .unwrap_or_else(|| "Documento não encontrado".to_owned())
            }),
            attendance: item.saiop_id.map(|id| {
                store
                    .list_saiop_attendances()
                    .ok()
                    .and_then(|list| list.into_iter().find(|a| a.id == id))
                    .map(|a| match store.trashed_attendances() {
                        Ok(trashed) if trashed.contains(&id) => {
                            format!("{} (Atendimento na Lixeira)", attendance_name(&a))
                        }
                        _ => attendance_name(&a),
                    })
                    .unwrap_or_else(|| "Atendimento não encontrado".to_owned())
            }),
            task: item.task_id.map(|id| {
                store
                    .list_tasks()
                    .ok()
                    .and_then(|list| list.into_iter().find(|t| t.id == id))
                    .map(|t| t.title)
                    .unwrap_or_else(|| "Tarefa não encontrada".to_owned())
            }),
        };
    }

    /// A blank use. `resource_uid` and `day` (ISO) are proposals, `link`
    /// ties it to something.
    fn new_use(
        &mut self,
        store: &Store,
        resource_uid: Option<&str>,
        day: Option<&str>,
        link: Option<UseLink>,
    ) -> Result<(), String> {
        if self.dirty() {
            return Err(BLOCKED.to_owned());
        }
        let now = now_moment();
        let (start, end) = match day {
            Some(day) => times_for_day(day, &now),
            None => default_times(&now),
        };
        let mut item = ResourceUse {
            start,
            end,
            ..Default::default()
        };
        let active: Vec<Resource> = store
            .list_resources()
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|r| r.status == ResourceStatus::Active)
            .collect();
        item.resource_uid = match resource_uid {
            Some(uid) => uid.to_owned(),
            None if active.len() == 1 => active[0].uid.clone(),
            None => String::new(),
        };
        match link {
            Some(UseLink::Document(id)) => item.document_id = Some(id),
            Some(UseLink::Attendance(id)) => item.saiop_id = Some(id),
            Some(UseLink::Task(id)) => item.task_id = Some(id),
            None => {}
        }
        if self.view == View::Register {
            self.view = View::Now;
        }
        self.load_use(store, item);
        Ok(())
    }

    fn new_resource(&mut self) {
        if self.dirty() {
            self.set_notice(BLOCKED, true);
            return;
        }
        self.view = View::Register;
        self.close_ficha();
        let fresh = Resource::default();
        self.res_saved = Some(fresh.clone());
        self.res_editor = Some(fresh);
        self.res_version = None;
        self.focus_first = true;
    }

    fn open_use(&mut self, store: &Store, data: &Data, uid: &str) {
        if self.dirty() {
            if !self.use_editor.as_ref().is_some_and(|e| e.uid == uid) {
                self.set_notice(BLOCKED, true);
            }
            return;
        }
        if let Some(item) = data.uses.iter().find(|u| u.uid == uid) {
            self.load_use(store, item.clone());
        }
    }

    fn open_resource(&mut self, store: &Store, data: &Data, uid: &str) {
        if self.dirty() {
            if !self.res_editor.as_ref().is_some_and(|e| e.uid == uid) {
                self.set_notice(BLOCKED, true);
            }
            return;
        }
        if let Some(item) = data.resources.iter().find(|r| r.uid == uid) {
            self.load_resource(store, item.clone());
        }
    }

    // -- the area -------------------------------------------------------------

    /// Draws the area. Returns what the person asked to open from a link.
    pub fn show(&mut self, ui: &mut egui::Ui, store: &mut Store) -> Option<Ask> {
        // The one clock reading of the frame.
        let now = now_moment();
        let today = parse_moment(&now)
            .map(|m| m.date())
            .unwrap_or_else(|_| chrono::Local::now().date_naive());
        let (resources, uses) = match (store.list_resources(), store.list_resource_uses()) {
            (Ok(resources), Ok(uses)) => (resources, uses),
            (Err(e), _) | (_, Err(e)) => {
                notice_line(
                    ui,
                    &format!("Não foi possível carregar os recursos: {e}"),
                    Tone::Danger,
                );
                return None;
            }
        };
        #[cfg(feature = "shots")]
        let (resources, uses) = if self.shots_empty {
            (Vec::new(), Vec::new())
        } else {
            (resources, uses)
        };
        let data = Data {
            now,
            today,
            resources,
            uses,
        };
        let counts = day_counts(&data.uses, data.today, &data.now);
        let in_use = data
            .uses
            .iter()
            .filter(|u| u.status == UseStatus::InUse)
            .count();

        // The ficha is a panel on the right; the rest is drawn after it.
        if self.use_editor.is_some() {
            self.use_ficha(ui, store, &data);
        } else if self.res_editor.is_some() {
            self.resource_ficha(ui, store, &data);
        }
        let room = ui.available_rect_before_wrap();
        let room = egui::Rect::from_min_max(
            room.min + egui::vec2(20.0, 14.0),
            room.max - egui::vec2(20.0, 0.0),
        );
        let mut content = ui.new_child(egui::UiBuilder::new().max_rect(room));
        // Whatever is too wide for the room is cut, never drawn over the ficha.
        content.set_clip_rect(
            room.expand2(egui::vec2(20.0, 0.0))
                .intersect(ui.clip_rect()),
        );
        let ui = &mut content;
        ui.spacing_mut().item_spacing.y = S2;

        // ---- Area header --------------------------------------------------
        let mut shown_for_export: Vec<ResourceUse> = Vec::new();
        // The counts sit beside the name when there is room, under it when not.
        let inline_pills = ui.available_width() >= 700.0;
        let pills = |ui: &mut egui::Ui| {
            if in_use > 0 {
                widgets::pill(ui, format!("{in_use} em uso"), Tone::Violet);
            }
            if counts.reservations_today > 0 {
                widgets::pill(
                    ui,
                    crate::labels::count(
                        counts.reservations_today,
                        "reserva hoje",
                        "reservas hoje",
                    ),
                    Tone::Warn,
                );
            }
            if counts.overdue > 0 {
                widgets::pill(
                    ui,
                    crate::labels::count(
                        counts.overdue,
                        "devolução atrasada",
                        "devoluções atrasadas",
                    ),
                    Tone::Danger,
                );
            }
        };
        ui.horizontal(|ui| {
            widgets::heading(ui, "Recursos");
            crate::help_ui::help(
                ui,
                format!(
                    "Salas, livros e equipamentos do gabinete: {} e {}. Cada reserva ou empréstimo é um uso, com início e fim previsto.",
                    crate::labels::count(data.resources.len(), "recurso", "recursos"),
                    crate::labels::count(data.uses.len(), "uso", "usos"),
                ),
            );
            if inline_pills {
                ui.add_space(S2);
                pills(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.view == View::Register {
                    if ui
                        .add(widgets::primary(format!("{} Novo recurso", icon::PLUS)))
                        .on_hover_text("Cadastra uma sala, um equipamento, um livro ou outro recurso. (Ctrl+N)")
                        .clicked()
                    {
                        self.new_resource();
                    }
                } else if ui
                    .add(widgets::primary(format!("{} Reservar", icon::PLUS)))
                    .on_hover_text("Marca o uso de um recurso, agora ou para depois. (Ctrl+N)")
                    .clicked()
                {
                    if let Err(why) = self.new_use(store, None, None, None) {
                        self.set_notice(why, true);
                    }
                }
                if self.view == View::Now {
                    let (button, _) = egui::containers::menu::MenuButton::from_button(
                        widgets::secondary(icon::MORE),
                    )
                    .ui(ui, |ui| {
                        ui.set_min_width(190.0);
                        if ui
                            .add(egui::Button::new(format!(
                                "{} Exportar esta lista…",
                                icon::EXPORT
                            )))
                            .on_hover_text("Grava num arquivo CSV os usos que a lista mostra agora, com os filtros escolhidos.")
                            .clicked()
                        {
                            self.export_wanted = true;
                            ui.close();
                        }
                    });
                    button.on_hover_text("Mais ações");
                }
            });
        });

        if !inline_pills {
            ui.horizontal_wrapped(|ui| pills(ui));
        }

        if !self.message.is_empty() {
            let tone = if self.error { Tone::Danger } else { Tone::Info };
            if notice_line(ui, &self.message.clone(), tone) {
                self.message.clear();
            }
        }

        // ---- Tabs ------------------------------------------------------------
        let mut picked = self.view;
        widgets::tab_row(ui, |ui| {
            for (view, label) in [
                (View::Now, "Agora e próximos"),
                (View::Calendar, "Calendário"),
                (View::Register, "Recursos"),
            ] {
                if widgets::tab(ui, self.view == view, label, false).clicked() {
                    picked = view;
                }
            }
        });
        self.view = picked;

        let mut open_use: Option<String> = None;
        let mut open_resource: Option<String> = None;
        let avail = ui.available_height();
        match self.view {
            View::Now => self.view_now(ui, store, &data, &mut open_use, &mut shown_for_export),
            View::Calendar => self.view_calendar(ui, store, &data, avail, &mut open_use),
            View::Register => self.view_register(ui, store, &data, &mut open_resource),
        }
        if let Some(uid) = open_use {
            self.open_use(store, &data, &uid);
        }
        if let Some(uid) = open_resource {
            self.open_resource(store, &data, &uid);
        }
        if let Some(uid) = self.pending_open_use.take() {
            self.open_use(store, &data, &uid);
        }
        if std::mem::take(&mut self.export_wanted) {
            self.export_list(store, &data, &shown_for_export);
        }
        self.ask.take()
    }

    /// "Exportar esta lista…": the uses on screen, as the CSV of the
    /// exported data, to a file the person chooses.
    fn export_list(&mut self, store: &Store, data: &Data, shown: &[ResourceUse]) {
        if shown.is_empty() {
            self.set_notice("A lista está vazia: não há usos para exportar.", true);
            return;
        }
        let Some(path) = crate::windows_ui::save_file(
            "Exportar usos de recursos",
            "usos-de-recursos.csv",
            &[("Planilha CSV", "*.csv")],
        ) else {
            return;
        };
        let text = export_text(store, data, shown);
        match std::fs::write(&path, text) {
            Ok(()) => self.set_notice(
                format!(
                    "{} para {}.",
                    crate::labels::count(shown.len(), "uso exportado", "usos exportados"),
                    path.display()
                ),
                false,
            ),
            Err(e) => self.set_notice(format!("Não foi possível gravar o arquivo: {e}"), true),
        }
    }
}

/// The CSV of the uses on screen: the file of the exported data, with the
/// number of each linked document and the reference of each atendimento.
fn export_text(store: &Store, data: &Data, shown: &[ResourceUse]) -> String {
    let documents: BTreeMap<i64, String> = store
        .list_documents("")
        .unwrap_or_default()
        .into_iter()
        .map(|d| (d.id, d.document_number))
        .collect();
    let attendances: BTreeMap<i64, String> = store.attendance_references().unwrap_or_default();
    crate::export::resource_uses_csv(&data.resources, shown, &documents, &attendances, &data.now)
}

/// Said when another ficha has unsaved changes.
const BLOCKED: &str =
    "Salve ou descarte as alterações do recurso ou do uso que está aberto antes de abrir outro.";

/// A message of the screen: one soft-coloured line with a close button.
/// Returns true when it was closed.
fn notice_line(ui: &mut egui::Ui, text: &str, tone: Tone) -> bool {
    let (fg, bg) = tone.colors();
    let mut closed = false;
    egui::Frame::new()
        .fill(bg)
        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let glyph = if tone == Tone::Danger {
                    icon::ERROR
                } else {
                    icon::INFO
                };
                ui.label(RichText::new(glyph).size(16.0).color(fg));
                ui.scope(|ui| {
                    ui.set_max_width((ui.available_width() - 36.0).max(80.0));
                    ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if widgets::icon_button(ui, icon::CLOSE, "Fechar").clicked() {
                        closed = true;
                    }
                });
            });
        });
    closed
}

// ---------------------------------------------------------------------------
// Views

/// The little marks of what a use is linked to.
fn link_marks(ui: &mut egui::Ui, item: &ResourceUse) {
    let p = c();
    for (on, glyph, hint) in [
        (item.task_id.is_some(), icon::TASKS, "Ligado a uma tarefa"),
        (
            item.saiop_id.is_some(),
            icon::ATTENDANCES,
            "Ligado a um atendimento",
        ),
        (
            item.document_id.is_some(),
            icon::DOCUMENT,
            "Ligado a um documento",
        ),
    ] {
        if on {
            ui.label(RichText::new(glyph).size(15.0).color(p.muted))
                .on_hover_text(hint);
        }
    }
}

/// One use as a row of a list: the resource, who has it and when, the
/// situation and the links. True when it was clicked.
fn use_row(ui: &mut egui::Ui, item: &ResourceUse, data: &Data, selected: bool) -> bool {
    let (label, tone) = status_pill(item, &data.now);
    let name = data.name(&item.resource_uid);
    let links = usize::from(item.document_id.is_some())
        + usize::from(item.saiop_id.is_some())
        + usize::from(item.task_id.is_some());
    pick_row(ui, ("use-row", item.uid.as_str()), selected, 14, |ui| {
        ui.horizontal(|ui| {
            let right = 84.0 + 21.0 * links as f32 + if item.quantity > 1 { 34.0 } else { 0.0 };
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - right).max(60.0));
                ui.add(
                    egui::Label::new(
                        RichText::new(name).font(theme::font_strong(theme::SIZE_BODY)),
                    )
                    .truncate(),
                );
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                widgets::pill(ui, label, tone);
                link_marks(ui, item);
                if item.quantity > 1 {
                    widgets::small_muted(ui, format!("× {}", item.quantity))
                        .on_hover_text(format!("Quantidade: {}", item.quantity));
                }
            });
        });
        let who = item.who.trim();
        let sector = item.sector.trim();
        let person = match (who.is_empty(), sector.is_empty()) {
            (false, false) => format!("{who} — {sector}"),
            (false, true) => who.to_owned(),
            (true, false) => sector.to_owned(),
            (true, true) => String::new(),
        };
        let mut line = period_text(&item.start, &item.end);
        if !person.is_empty() {
            line = format!("{person}  ·  {line}");
        }
        ui.add(
            egui::Label::new(RichText::new(line).size(theme::SIZE_SMALL).color(c().muted))
                .truncate(),
        );
    })
    .clicked()
}

/// "Projetor · Sala 12": the name and, when there is one, where it is kept.
fn place_label(r: &Resource) -> String {
    let place = r.location.trim();
    if place.is_empty() {
        r.name.clone()
    } else {
        format!("{} · {place}", r.name)
    }
}

/// The name in strong type and, after it, where it is kept in small muted
/// type, as one line that is cut as a whole.
fn name_with_place(name: &str, place: &str, color: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        name,
        0.0,
        egui::TextFormat {
            font_id: theme::font_strong(theme::SIZE_BODY),
            color,
            ..Default::default()
        },
    );
    let place = place.trim();
    if !place.is_empty() {
        job.append(
            &format!("  ·  {place}"),
            0.0,
            egui::TextFormat {
                font_id: theme::font(theme::SIZE_SMALL),
                color: c().muted,
                valign: egui::Align::Center,
                ..Default::default()
            },
        );
    }
    job
}

/// A list of rows inside a white box with an outline.
fn list_box<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::new()
        .fill(c().surface)
        .stroke(egui::Stroke::new(1.0, c().outline))
        .corner_radius(egui::CornerRadius::same(theme::RADIUS_CARD))
        .inner_margin(egui::Margin::ZERO)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
        .inner
}

impl ResourcesPanel {
    fn clear_filters(&mut self) {
        self.filters = Filters::default();
    }

    /// View 1: what is late, in use, today and next.
    fn view_now(
        &mut self,
        ui: &mut egui::Ui,
        store: &Store,
        data: &Data,
        open: &mut Option<String>,
        shown_for_export: &mut Vec<ResourceUse>,
    ) {
        let advanced = self.filters.status.is_some()
            || !self.filters.from.is_empty()
            || !self.filters.to.is_empty()
            || !self.filters.resource.is_empty();
        ui.add_space(S1);
        ui.horizontal_wrapped(|ui| {
            let clearable = self.filters.active() || self.show_old;
            let reserve = 150.0 + 250.0 + if clearable { 70.0 } else { 0.0 };
            let width = (ui.available_width() - reserve).max(160.0);
            let search = widgets::search(
                ui,
                &mut self.filters.query,
                "Buscar recurso, quem, setor ou finalidade",
                width,
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if widgets::chip(
                ui,
                self.filters_open || advanced,
                format!(
                    "{} Filtros {}",
                    icon::FILTER,
                    if self.filters_open { icon::UP } else { icon::DOWN }
                ),
            )
            .clicked()
            {
                self.filters_open = !self.filters_open;
            }
            if widgets::chip(ui, self.show_old, "Ver mais antigos / encerrados")
                .on_hover_text("Inclui os usos já devolvidos, os cancelados e as reservas que passaram sem uso.")
                .clicked()
            {
                self.show_old = !self.show_old;
            }
            if clearable && ui.add(widgets::quiet("Limpar")).clicked() {
                self.clear_filters();
                self.show_old = false;
            }
        });
        if self.filters_open || advanced {
            widgets::card(ui, |ui| {
                ui.columns(2, |cols| {
                    labeled(&mut cols[0], "Situação", |ui| {
                        let text = self
                            .filters
                            .status
                            .map(|s| s.label().to_owned())
                            .unwrap_or_else(|| "Todas".to_owned());
                        pick(ui, "res-filter-status", text, |ui| {
                            ui.selectable_value(&mut self.filters.status, None, "Todas");
                            for status in [
                                UseStatus::Reserved,
                                UseStatus::InUse,
                                UseStatus::Returned,
                                UseStatus::Cancelled,
                            ] {
                                ui.selectable_value(
                                    &mut self.filters.status,
                                    Some(status),
                                    status.label(),
                                );
                            }
                        });
                    });
                    labeled(&mut cols[1], "Recurso", |ui| {
                        let text = data
                            .resource(&self.filters.resource)
                            .map(|r| r.name.clone())
                            .unwrap_or_else(|| "Todos".to_owned());
                        pick(ui, "res-filter-resource", text, |ui| {
                            ui.selectable_value(&mut self.filters.resource, String::new(), "Todos");
                            for r in &data.resources {
                                ui.selectable_value(
                                    &mut self.filters.resource,
                                    r.uid.clone(),
                                    r.name.as_str(),
                                );
                            }
                        });
                    });
                });
                ui.add_space(S2);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = S4;
                    labeled(ui, "Período: de", |ui| {
                        crate::labels::date_field(ui, "res-from", &mut self.filters.from);
                    });
                    labeled(ui, "até", |ui| {
                        crate::labels::date_field(ui, "res-to", &mut self.filters.to);
                    });
                });
            });
        }

        let selected_items: Vec<&ResourceUse> = data
            .uses
            .iter()
            .filter(|u| use_matches(u, data.resource(&u.resource_uid), &self.filters))
            .collect();
        let groups = group_uses(&selected_items, data.today, &data.now);
        let closed_asked = matches!(
            self.filters.status,
            Some(UseStatus::Returned | UseStatus::Cancelled)
        );
        let with_old = self.show_old || closed_asked;
        // What the list shows is what "Exportar esta lista…" writes.
        for group in [
            &groups.overdue,
            &groups.in_use,
            &groups.today,
            &groups.next_days,
            &groups.later,
        ] {
            shown_for_export.extend(group.iter().map(|u| (*u).clone()));
        }
        if with_old {
            shown_for_export.extend(groups.older.iter().map(|u| (*u).clone()));
        }

        let open_uid = self.use_editor.as_ref().map(|e| e.uid.clone());
        let mut any = false;
        egui::ScrollArea::vertical()
            .id_salt("res-now-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let p = c();
                ui.spacing_mut().item_spacing.y = S2;
                let sections: [(&str, &Vec<&ResourceUse>, Option<egui::Color32>); 6] = [
                    ("Atrasados", &groups.overdue, Some(p.danger)),
                    ("Em uso agora", &groups.in_use, None),
                    ("Hoje", &groups.today, None),
                    ("Próximos dias", &groups.next_days, None),
                    ("Mais adiante", &groups.later, None),
                    (
                        "Mais antigos e encerrados",
                        if with_old { &groups.older } else { &EMPTY },
                        None,
                    ),
                ];
                for (title, items, color) in sections {
                    if items.is_empty() {
                        continue;
                    }
                    any = true;
                    ui.add_space(S1);
                    widgets::overline(ui, &format!("{title} · {}", items.len()), color);
                    list_box(ui, |ui| {
                        for item in items {
                            let is_open = open_uid.as_deref() == Some(item.uid.as_str());
                            if use_row(ui, item, data, is_open) {
                                *open = Some(item.uid.clone());
                            }
                        }
                    });
                }
                if !any {
                    self.empty_now(ui, store, data, &groups);
                }
                ui.add_space(S5_GAP);
            });
    }

    /// Nothing to list: say why, and the way out.
    fn empty_now(&mut self, ui: &mut egui::Ui, store: &Store, data: &Data, groups: &Groups<'_>) {
        ui.add_space(S3);
        let query = self.filters.query.trim().to_owned();
        let named = self.filters.named(&data.resources);
        if data.resources.is_empty() {
            widgets::muted(
                ui,
                "Ainda não há recursos. Cadastre uma sala, um equipamento ou um livro para poder reservar.",
            );
            if ui.add(widgets::secondary("Cadastrar um recurso")).clicked() {
                self.new_resource();
            }
        } else if data.uses.is_empty() {
            widgets::muted(
                ui,
                "Ainda não há usos. Use “Reservar” para marcar o primeiro.",
            );
            if ui.add(widgets::secondary("Reservar")).clicked() {
                if let Err(why) = self.new_use(store, None, None, None) {
                    self.set_notice(why, true);
                }
            }
        } else if self.filters.active() {
            let mut active = Vec::new();
            if !query.is_empty() {
                active.push(format!("busca “{query}”"));
            }
            active.extend(named);
            widgets::muted(ui, format!("Nenhum uso com {}.", active.join(", ")));
            if ui.add(widgets::quiet("Limpar filtros")).clicked() {
                self.clear_filters();
            }
        } else if !groups.older.is_empty() {
            widgets::muted(
                ui,
                "Nada em uso nem reservado. Os usos encerrados aparecem em “Ver mais antigos / encerrados”.",
            );
            if ui
                .add(widgets::quiet("Ver mais antigos / encerrados"))
                .clicked()
            {
                self.show_old = true;
            }
        } else {
            widgets::muted(ui, "Nada em uso nem reservado.");
        }
    }

    // -- calendar --------------------------------------------------------------

    /// View 2: the month, all the resources or one.
    fn view_calendar(
        &mut self,
        ui: &mut egui::Ui,
        store: &Store,
        data: &Data,
        avail: f32,
        open: &mut Option<String>,
    ) {
        use crate::app::calendar::{
            grid_row_h, line_rect, lines_that_fit, long_date, month_grid, month_nav, month_weeks,
            paint_line,
        };
        use chrono::Datelike;
        let p = c();
        ui.add_space(S1);
        let (mut year, mut month) = self
            .cal_month
            .unwrap_or((data.today.year(), data.today.month()));
        ui.horizontal(|ui| {
            let text = data
                .resource(&self.cal_resource)
                .map(|r| r.name.clone())
                .unwrap_or_else(|| "Todos os recursos".to_owned());
            ui.scope(|ui| {
                ui.set_width(250.0);
                pick(ui, "res-cal-resource", text, |ui| {
                    ui.selectable_value(&mut self.cal_resource, String::new(), "Todos os recursos");
                    for r in &data.resources {
                        ui.selectable_value(&mut self.cal_resource, r.uid.clone(), r.name.as_str());
                    }
                });
            });
            ui.add_space(S3);
            let shown = (year, month);
            (year, month) = month_nav(ui, shown, data.today);
            if (year, month) != shown {
                self.cal_day.clear();
            }
        });
        self.cal_month = Some((year, month));
        ui.add_space(S1);

        let weeks = month_weeks(year, month);
        let (Some(first), Some(last)) = (weeks.first().map(|w| w[0]), weeks.last().map(|w| w[6]))
        else {
            return;
        };
        let by_day = uses_by_day(&data.uses, &self.cal_resource, first, last);
        let one_resource = !self.cal_resource.is_empty();
        let row_h = grid_row_h(avail - 40.0, weeks.len());
        let base = ui.make_persistent_id("resources-calendar");
        let selected = self.cal_day.clone();
        let scroll_to_day = std::mem::take(&mut self.cal_scroll);
        let mut chosen_use: Option<String> = None;
        let open_uid = self.use_editor.as_ref().map(|e| e.uid.clone());
        let (new_day, reserve_day) = egui::ScrollArea::vertical()
            .id_salt("res-calendar-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let chosen = month_grid(
                    ui,
                    base,
                    (year, month),
                    data.today,
                    &selected,
                    row_h,
                    |_| true,
                    |ui, painter, cell| {
                        let items: &[&ResourceUse] = if cell.in_month {
                            by_day.get(cell.iso).map(Vec::as_slice).unwrap_or(&[])
                        } else {
                            &[]
                        };
                        let mut more_clicked = false;
                        let lines = lines_that_fit(cell.row_h);
                        let shown = if items.len() > lines {
                            lines.saturating_sub(1)
                        } else {
                            items.len()
                        };
                        for (i, item) in items.iter().take(shown).enumerate() {
                            let line = line_rect(cell.rect, cell.col_w, i);
                            let (_, tone) = status_pill(item, &data.now);
                            let (fg, bg) = tone.colors();
                            painter.rect_filled(line, egui::CornerRadius::same(3), bg);
                            let when = if moment_date(&item.start) == cell.iso {
                                moment_time(&item.start)
                            } else {
                                "…".to_owned()
                            };
                            let what = if one_resource {
                                item.who.trim().to_owned()
                            } else {
                                data.name(&item.resource_uid).to_owned()
                            };
                            paint_line(painter, line, &format!("{when} {what}"), fg);
                            let response = ui
                                .interact(
                                    line,
                                    base.with(("cal-item", cell.iso, item.uid.as_str())),
                                    egui::Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(use_line_hover(item, data));
                            if response.clicked() {
                                chosen_use = Some(item.uid.clone());
                            }
                        }
                        if items.len() > shown {
                            let line = line_rect(cell.rect, cell.col_w, shown);
                            let rest = &items[shown..];
                            paint_line(painter, line, &format!("+{}", rest.len()), p.muted);
                            let list = rest
                                .iter()
                                .map(|item| use_line_hover(item, data))
                                .collect::<Vec<_>>()
                                .join("\n");
                            let response = ui
                                .interact(
                                    line,
                                    base.with(("cal-more", cell.iso)),
                                    egui::Sense::click(),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .on_hover_text(list);
                            if response.clicked() {
                                more_clicked = true;
                            }
                        }
                        more_clicked
                    },
                );
                // The day clicked opens under the grid; clicking it again closes it.
                let chosen_now = chosen.is_some();
                let mut day = selected.clone();
                if let Some(iso) = chosen {
                    day = if selected == iso { String::new() } else { iso };
                }
                let mut reserve_day = None;
                if let Ok(date) = NaiveDate::parse_from_str(&day, "%Y-%m-%d") {
                    ui.add_space(S3);
                    let mut close = false;
                    let header = ui.horizontal(|ui| {
                        widgets::overline(ui, &long_date(date), None);
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            close = ui.add(widgets::quiet("Fechar")).clicked();
                            if ui
                                .add(widgets::secondary("Reservar neste dia"))
                                .on_hover_text("Abre um uso novo com o início neste dia.")
                                .clicked()
                            {
                                reserve_day = Some(day.clone());
                            }
                        });
                    });
                    if scroll_to_day || chosen_now {
                        header.response.scroll_to_me(Some(egui::Align::TOP));
                    }
                    ui.add_space(S1);
                    let items = by_day.get(&day).map(Vec::as_slice).unwrap_or(&[]);
                    if items.is_empty() {
                        widgets::muted(ui, "Nenhum uso neste dia.");
                    } else {
                        list_box(ui, |ui| {
                            for item in items {
                                let is_open = open_uid.as_deref() == Some(item.uid.as_str());
                                if use_row(ui, item, data, is_open) {
                                    chosen_use = Some(item.uid.clone());
                                }
                            }
                        });
                    }
                    ui.add_space(S4);
                    if close {
                        day.clear();
                    }
                }
                (day, reserve_day)
            })
            .inner;
        self.cal_day = new_day;
        if let Some(day) = reserve_day {
            let resource = (!self.cal_resource.is_empty()).then(|| self.cal_resource.clone());
            if let Err(why) = self.new_use(store, resource.as_deref(), Some(&day), None) {
                self.set_notice(why, true);
            }
        }
        if chosen_use.is_some() {
            *open = chosen_use;
        }
    }

    // -- register ---------------------------------------------------------------

    /// View 3: the register of resources.
    fn view_register(
        &mut self,
        ui: &mut egui::Ui,
        _store: &Store,
        data: &Data,
        open: &mut Option<String>,
    ) {
        ui.add_space(S1);
        ui.horizontal_wrapped(|ui| {
            let width = (ui.available_width() - 190.0).max(160.0);
            let search = widgets::search(
                ui,
                &mut self.reg_query,
                "Buscar por nome, local ou identificação",
                width,
            );
            if std::mem::take(&mut self.focus_search) {
                search.request_focus();
            }
            if widgets::chip(ui, !self.hide_inactive, "Mostrar fora de uso").clicked() {
                self.hide_inactive = !self.hide_inactive;
            }
        });
        let query = fold_text(self.reg_query.trim());
        let items: Vec<&Resource> = data
            .resources
            .iter()
            .filter(|r| !(self.hide_inactive && r.status == ResourceStatus::Inactive))
            .filter(|r| {
                query.is_empty()
                    || query.split_whitespace().all(|word| {
                        fold_text(&format!("{} {} {}", r.name, r.location, r.identification))
                            .contains(word)
                    })
            })
            .collect();
        let open_uid = self.res_editor.as_ref().map(|e| e.uid.clone());
        egui::ScrollArea::vertical()
            .id_salt("res-register-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(S1);
                if items.is_empty() {
                    ui.add_space(S3);
                    if data.resources.is_empty() {
                        widgets::muted(
                            ui,
                            "Ainda não há recursos. Cadastre uma sala, um equipamento, um livro ou o que o gabinete empresta com “Novo recurso”.",
                        );
                        if ui.add(widgets::secondary("Novo recurso")).clicked() {
                            self.new_resource();
                        }
                    } else {
                        widgets::muted(ui, "Nenhum recurso encontrado.");
                        if ui.add(widgets::quiet("Limpar a busca")).clicked() {
                            self.reg_query.clear();
                            self.hide_inactive = false;
                        }
                    }
                    return;
                }
                list_box(ui, |ui| {
                    for r in items {
                        let is_open = open_uid.as_deref() == Some(r.uid.as_str());
                        if resource_row(ui, r, data, is_open) {
                            *open = Some(r.uid.clone());
                        }
                    }
                });
                ui.add_space(S5_GAP);
            });
    }
}

/// An empty list, for sections that are switched off.
static EMPTY: Vec<&ResourceUse> = Vec::new();
const S5_GAP: f32 = 24.0;

/// "Servidor B · 10/11 14:00–16:00 · Em uso", for hovering.
fn use_line_hover(item: &ResourceUse, data: &Data) -> String {
    let (text, _, label) = use_line(data.name(&item.resource_uid), item, &data.now);
    format!("{text}\n{label}")
}

/// One resource as a row of the register; true when it was clicked.
fn resource_row(ui: &mut egui::Ui, r: &Resource, data: &Data, selected: bool) -> bool {
    let inactive = r.status == ResourceStatus::Inactive;
    let taken = taken_now(&data.uses, &r.uid, &data.now);
    pick_row(ui, ("resource-row", r.uid.as_str()), selected, 14, |ui| {
        ui.horizontal(|ui| {
            let right = 220.0;
            ui.scope(|ui| {
                ui.set_max_width((ui.available_width() - right).max(60.0));
                let color = if inactive { c().muted } else { c().text };
                ui.add(egui::Label::new(name_with_place(&r.name, &r.location, color)).truncate());
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if inactive {
                    widgets::pill(ui, r.status.label(), Tone::Neutral);
                } else {
                    widgets::pill(ui, r.status.label(), Tone::Ok);
                }
                let (text, tone) = if taken > 0 {
                    (
                        format!("em uso agora: {taken} de {}", r.quantity),
                        Tone::Violet,
                    )
                } else {
                    (
                        format!("livre: {} de {}", r.quantity, r.quantity),
                        Tone::Neutral,
                    )
                };
                if !inactive {
                    widgets::pill(ui, text, tone);
                }
            });
        });
        let mut line = Vec::new();
        if r.quantity > 1 {
            line.push(format!("Quantidade: {}", r.quantity));
        }
        if !r.identification.trim().is_empty() {
            line.push(r.identification.trim().to_owned());
        }
        if !line.is_empty() {
            ui.add(
                egui::Label::new(
                    RichText::new(line.join("  ·  "))
                        .size(theme::SIZE_SMALL)
                        .color(c().muted),
                )
                .truncate(),
            );
        }
    })
    .clicked()
}

// ---------------------------------------------------------------------------
// The ficha of a use

/// The sentence the person reads for an error of the library: the clash
/// marker is dropped and the sentence kept.
fn error_sentence(text: &str, what: &str) -> String {
    if text.contains(resources::HORARIO_OCUPADO) {
        strip_marker(text).to_owned()
    } else {
        format!("Não foi possível {what}: {text}")
    }
}

impl ResourcesPanel {
    fn use_ficha(&mut self, ui: &mut egui::Ui, store: &mut Store, data: &Data) {
        let Some(mut ed) = self.use_editor.clone() else {
            return;
        };
        let p = c();
        let is_dirty = self.dirty();
        let mut action: Option<UseAction> = None;
        let width = FICHA_WIDTH.min(ui.available_width() * 0.62);

        egui::Panel::right("resources-ficha")
            .exact_size(width)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.surface))
            .show(ui, |ui| {
                // ---- Footer, fixed at the bottom ------------------------------
                egui::Panel::bottom("resources-ficha-foot")
                    .frame(
                        egui::Frame::new()
                            .fill(p.surface)
                            .inner_margin(egui::Margin::symmetric(16, 10)),
                    )
                    .show(ui, |ui| {
                        self.use_footer(ui, &ed, is_dirty, &mut action);
                    });

                // ---- Header ----------------------------------------------------
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = S2;
                        ui.horizontal(|ui| {
                            let reserve = 40.0 + if is_dirty { 90.0 } else { 0.0 };
                            ui.scope(|ui| {
                                ui.set_max_width((ui.available_width() - reserve).max(80.0));
                                let title = if ed.uid.is_empty() {
                                    "Novo uso".to_owned()
                                } else {
                                    data.name(&ed.resource_uid).to_owned()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(title).font(theme::font_strong(17.0)),
                                    )
                                    .truncate(),
                                );
                            });
                            if is_dirty {
                                widgets::pill(ui, "não salvo", Tone::Warn);
                            }
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add_enabled_ui(!is_dirty, |ui| {
                                            widgets::icon_button(ui, icon::CLOSE, "Fechar ficha")
                                        })
                                        .inner
                                        .on_disabled_hover_text(
                                            "Salve ou descarte as alterações antes de fechar.",
                                        )
                                        .clicked()
                                    {
                                        action = Some(UseAction::Close);
                                    }
                                },
                            );
                        });
                        if !ed.uid.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                let (label, tone) = status_pill(&ed, &data.now);
                                widgets::pill(ui, label, tone);
                            });
                        }
                    });

                // ---- Form ------------------------------------------------------
                egui::ScrollArea::vertical()
                    .id_salt("resources-use-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(16, 0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = S2;
                                self.use_form(ui, store, data, &mut ed, &mut action);
                                ui.add_space(S4);
                            });
                    });
            });

        self.use_editor = Some(ed.clone());
        if let Some(action) = action {
            self.run_use_action(store, data, ed, action);
        }
    }

    fn use_footer(
        &mut self,
        ui: &mut egui::Ui,
        ed: &ResourceUse,
        is_dirty: bool,
        action: &mut Option<UseAction>,
    ) {
        let p = c();
        ui.spacing_mut().item_spacing.y = S2;
        let closed = matches!(ed.status, UseStatus::Returned | UseStatus::Cancelled);
        let new = ed.uid.is_empty();
        if self.confirm_delete_use && !new {
            let (fg, bg) = Tone::Warn.colors();
            egui::Frame::new()
                .fill(bg)
                .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            RichText::new("Mover este uso para a Lixeira? O horário fica livre para outras reservas. O recurso, o documento e a tarefa ligados permanecem.")
                                .color(fg),
                        )
                        .wrap(),
                    );
                    ui.horizontal(|ui| {
                        if ui.add(widgets::danger("Mover para a Lixeira")).clicked() {
                            *action = Some(UseAction::Delete);
                        }
                        if ui.add(widgets::secondary("Cancelar")).clicked() {
                            self.confirm_delete_use = false;
                        }
                    });
                });
        }
        ui.horizontal_wrapped(|ui| {
            if new {
                if ui
                    .add(widgets::primary("Reservar"))
                    .on_hover_text("Guarda a reserva para o horário escolhido.")
                    .clicked()
                {
                    *action = Some(UseAction::Reserve);
                }
                if ui
                    .add(widgets::secondary("Registrar uso agora"))
                    .on_hover_text("O uso começa agora: o início passa a ser o horário atual.")
                    .clicked()
                {
                    *action = Some(UseAction::StartNow);
                }
            } else if closed {
                if ui
                    .add(widgets::primary("Reabrir"))
                    .on_hover_text(if ed.status == UseStatus::Returned {
                        "Volta para “Em uso”: o recurso ainda não foi devolvido."
                    } else {
                        "Volta a ser uma reserva."
                    })
                    .clicked()
                {
                    *action = Some(UseAction::Reopen);
                }
            } else if self.returning {
                if ui
                    .add(widgets::primary("Confirmar devolução"))
                    .on_hover_text("Grava a devolução na data e hora informadas.")
                    .clicked()
                {
                    *action = Some(UseAction::ConfirmReturn);
                }
                if ui.add(widgets::secondary("Voltar")).clicked() {
                    *action = Some(UseAction::EndReturn);
                }
            } else {
                if ui
                    .add_enabled(is_dirty, widgets::primary("Salvar"))
                    .clicked()
                {
                    *action = Some(UseAction::Save);
                }
                if ed.status == UseStatus::Reserved {
                    if ui
                        .add(widgets::secondary("Registrar uso agora"))
                        .on_hover_text("O uso começa agora: situação “Em uso”.")
                        .clicked()
                    {
                        *action = Some(UseAction::StartNow);
                    }
                    if ui
                        .add(widgets::secondary("Cancelar a reserva"))
                        .on_hover_text("A reserva deixa de ocupar o recurso. O registro fica na lista de encerrados.")
                        .clicked()
                    {
                        *action = Some(UseAction::CancelReservation);
                    }
                } else {
                    if ui
                        .add(widgets::secondary("Registrar devolução"))
                        .on_hover_text("Informa quando o recurso voltou e encerra o uso.")
                        .clicked()
                    {
                        *action = Some(UseAction::BeginReturn);
                    }
                    if ui
                        .add(widgets::secondary("Prorrogar"))
                        .on_hover_text("Vai para o fim previsto, para informar a nova data e hora.")
                        .clicked()
                    {
                        *action = Some(UseAction::Extend);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            if ui
                .add_enabled(is_dirty, widgets::quiet("Descartar alterações"))
                .clicked()
            {
                *action = Some(UseAction::Revert);
            }
            if !new {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add_enabled(!is_dirty, widgets::danger("Mover para a Lixeira…"))
                        .on_hover_text("O uso sai da agenda e vai para a Lixeira, de onde pode ser restaurado se o horário ainda estiver livre.")
                        .on_disabled_hover_text("Salve ou descarte as alterações antes.")
                        .clicked()
                    {
                        self.confirm_delete_use = true;
                    }
                });
            }
        });
        let _ = p;
    }

    /// The fields of the ficha of a use, in sections.
    fn use_form(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        data: &Data,
        ed: &mut ResourceUse,
        action: &mut Option<UseAction>,
    ) {
        let p = c();
        let closed = matches!(ed.status, UseStatus::Returned | UseStatus::Cancelled);
        let uid = ed.uid.clone();
        if !self.use_error.is_empty() {
            let text = self.use_error.clone();
            if notice_line(ui, &text, Tone::Danger) {
                self.use_error.clear();
            }
        }
        if let Some(r) = data.resource(&ed.resource_uid) {
            if r.status == ResourceStatus::Inactive && !closed {
                notice_line(
                    ui,
                    "Este recurso está fora de uso: só é possível registrar devolução ou encerrar usos que já existem.",
                    Tone::Warn,
                );
            }
        }

        form_section(ui, "Recurso", |ui| {
            ui.add_enabled_ui(!closed, |ui| {
                labeled(ui, "Recurso", |ui| {
                    let text = data
                        .resource(&ed.resource_uid)
                        .map(place_label)
                        .unwrap_or_else(|| "Escolha o recurso".to_owned());
                    pick(ui, "res-use-resource", text, |ui| {
                        for r in &data.resources {
                            if r.status == ResourceStatus::Inactive && r.uid != ed.resource_uid {
                                continue;
                            }
                            let label = if r.quantity > 1 {
                                format!("{} ({})", place_label(r), r.quantity)
                            } else {
                                place_label(r)
                            };
                            ui.selectable_value(&mut ed.resource_uid, r.uid.clone(), label);
                        }
                    });
                });
                if let Some(r) = data.resource(&ed.resource_uid) {
                    ed.quantity = ed.quantity.clamp(1, r.quantity.max(1));
                    if r.quantity > 1 {
                        labeled(ui, "Quantidade", |ui| {
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::DragValue::new(&mut ed.quantity)
                                        .range(1..=r.quantity)
                                        .speed(0.2),
                                );
                                widgets::small_muted(ui, format!("de {}", r.quantity));
                            });
                        });
                    }
                }
            });
            if !closed {
                if let Some(r) = data.resource(&ed.resource_uid) {
                    if let (Ok(start), Ok(end)) =
                        (parse_moment(ed.start.trim()), parse_moment(ed.end.trim()))
                    {
                        if end > start {
                            let free = free_quantity(
                                r,
                                &data.uses,
                                ed.start.trim(),
                                ed.end.trim(),
                                &ed.uid,
                                &data.now,
                            );
                            let enough = free >= ed.quantity;
                            let text = if r.quantity == 1 {
                                if free >= 1 {
                                    "Livre neste horário".to_owned()
                                } else {
                                    "Ocupado neste horário".to_owned()
                                }
                            } else {
                                format!("{free} de {} livres neste horário", r.quantity)
                            };
                            ui.horizontal(|ui| {
                                widgets::pill(
                                    ui,
                                    text,
                                    if enough { Tone::Ok } else { Tone::Danger },
                                );
                            });
                        }
                    }
                }
            }
        });

        form_section(ui, "Quem usa", |ui| {
            ui.add_enabled_ui(!closed, |ui| {
                labeled(ui, "Quem", |ui| {
                    ui.horizontal(|ui| {
                        let width = (ui.available_width() - 56.0).max(80.0);
                        let field = ui.add(
                            egui::TextEdit::singleline(&mut ed.who)
                                .desired_width(width)
                                .hint_text("Nome de quem vai usar"),
                        );
                        if std::mem::take(&mut self.focus_first) {
                            field.request_focus();
                        }
                        if ui
                            .add(widgets::secondary("Eu"))
                            .on_hover_text("Preenche com o seu nome (o que está em Ajustes ▸ Equipe e sincronização).")
                            .clicked()
                        {
                            if let Ok(cfg) = store.load_intranet_config() {
                                ed.who = cfg.member_name;
                            }
                        }
                    });
                });
                labeled(ui, "Setor", |ui| {
                    ui.add(egui::TextEdit::singleline(&mut ed.sector).desired_width(f32::INFINITY));
                });
                labeled(ui, "Finalidade", |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut ed.purpose).desired_width(f32::INFINITY),
                    );
                });
            });
        });

        form_section(ui, "Período", |ui| {
            ui.add_enabled_ui(!closed, |ui| {
                labeled(ui, "Início", |ui| {
                    ui.horizontal(|ui| {
                        crate::labels::date_field(
                            ui,
                            ("res-start-date", uid.as_str()),
                            &mut self.form.start_date,
                        );
                        crate::labels::time_field(
                            ui,
                            ("res-start-time", uid.as_str()),
                            &mut self.form.start_time,
                        );
                    });
                });
                labeled(ui, "Fim previsto", |ui| {
                    ui.horizontal(|ui| {
                        let date = crate::labels::date_field(
                            ui,
                            ("res-end-date", uid.as_str()),
                            &mut self.form.end_date,
                        );
                        if std::mem::take(&mut self.focus_end) {
                            date.request_focus();
                        }
                        crate::labels::time_field(
                            ui,
                            ("res-end-time", uid.as_str()),
                            &mut self.form.end_time,
                        );
                    });
                });
                if let Some((check, times)) = &self.time_check {
                    let now_times = (
                        self.form.start_date.clone(),
                        self.form.start_time.clone(),
                        self.form.end_date.clone(),
                        self.form.end_time.clone(),
                    );
                    if &now_times == times {
                        let (label, text) = match check {
                            TimeCheck::EndAssumed => (
                                "confira o fim",
                                "O documento não diz até que horas: foi proposta 1 hora depois do início.",
                            ),
                            _ => (
                                "confira o horário",
                                "O documento não traz data e hora certas: este é o horário comum de uma nova reserva.",
                            ),
                        };
                        ui.horizontal_wrapped(|ui| {
                            widgets::pill(ui, label, Tone::Warn);
                            widgets::small_muted(ui, text);
                        });
                    }
                }
            });
            if self.returning || ed.status == UseStatus::Returned {
                let editable = self.returning;
                ui.add_enabled_ui(editable, |ui| {
                    labeled(ui, "Devolvido em", |ui| {
                        ui.horizontal(|ui| {
                            crate::labels::date_field(
                                ui,
                                ("res-ret-date", uid.as_str()),
                                &mut self.form.returned_date,
                            );
                            crate::labels::time_field(
                                ui,
                                ("res-ret-time", uid.as_str()),
                                &mut self.form.returned_time,
                            );
                        });
                    });
                });
                if self.returning {
                    widgets::small_muted(
                        ui,
                        "Confira a data e a hora em que o recurso voltou e confirme.",
                    );
                }
            }
            self.form.apply(ed);
            if self.returning {
                // The return is typed in the form; the use stays "Em uso"
                // until it is confirmed.
                ed.returned_at = None;
            }
            // The day of the resource, so a clash is seen before saving.
            if !closed && !ed.resource_uid.is_empty() {
                let day = moment_date(&ed.start);
                if !day.is_empty() {
                    let others =
                        day_occupation(&data.uses, &ed.resource_uid, &ed.uid, &day, &data.now);
                    ui.add_space(S1);
                    egui::Frame::new()
                        .fill(p.sunken)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 2.0;
                            widgets::field_label(
                                ui,
                                &format!("Ocupação do dia {}", crate::labels::date(&day)),
                            );
                            if others.is_empty() {
                                widgets::small_muted(ui, "Nenhum outro uso neste dia.");
                            }
                            let mine = (ed.start.trim().to_owned(), ed.end.trim().to_owned());
                            for item in others {
                                let (from, to) = item
                                    .occupies_at(&data.now)
                                    .unwrap_or((item.start.clone(), item.end.clone()));
                                let clips = |m: &str, edge: &str| {
                                    if moment_date(m) == day {
                                        moment_time(m)
                                    } else {
                                        edge.to_owned()
                                    }
                                };
                                let overlaps = from < mine.1 && mine.0 < to;
                                let mut text = format!(
                                    "{}–{} · {}",
                                    clips(&from, "00:00"),
                                    clips(&to, "24:00"),
                                    item.who.trim()
                                );
                                if item.quantity > 1 {
                                    text.push_str(&format!(" · × {}", item.quantity));
                                }
                                let color = if overlaps { p.warn } else { p.muted };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(text).size(theme::SIZE_SMALL).color(color),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                }
            }
        });

        form_section(ui, "Observações", |ui| {
            ui.add_enabled(
                !closed,
                egui::TextEdit::multiline(&mut ed.notes)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
        });

        self.links_section(ui, store, data, ed, action);
    }

    /// Document, atendimento and task of the use.
    fn links_section(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        data: &Data,
        ed: &mut ResourceUse,
        action: &mut Option<UseAction>,
    ) {
        let closed = matches!(ed.status, UseStatus::Returned | UseStatus::Cancelled);
        form_section(ui, "Vínculos", |ui| {
            #[cfg(feature = "shots")]
            if std::mem::take(&mut self.shots_scroll_links) {
                ui.scroll_to_cursor(Some(egui::Align::Min));
            }
            // Documento
            widgets::field_label(ui, "Documento");
            if let Some(id) = ed.document_id {
                let name = self
                    .link_names
                    .document
                    .clone()
                    .unwrap_or_else(|| "Documento".to_owned());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(name).font(theme::font_strong(theme::SIZE_BODY)),
                        )
                        .truncate(),
                    );
                    if ui.add(widgets::quiet("Abrir")).clicked() {
                        self.ask = Some(Ask::Document(id));
                    }
                    if ui
                        .add_enabled(!closed, widgets::quiet("Desligar"))
                        .clicked()
                    {
                        ed.document_id = None;
                        self.link_names.document = None;
                    }
                });
            } else if !closed {
                if let Some(doc) =
                    self.doc_picker
                        .show(ui, store, "Buscar por número, assunto ou texto")
                {
                    ed.document_id = Some(doc.id);
                    self.link_names.document = Some(doc.document_number);
                }
            } else {
                widgets::small_muted(ui, "Nenhum documento ligado.");
            }
            ui.add_space(S1);
            // Atendimento
            widgets::field_label(ui, "Atendimento");
            if let Some(id) = ed.saiop_id {
                let name = self
                    .link_names
                    .attendance
                    .clone()
                    .unwrap_or_else(|| "Atendimento".to_owned());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(name).font(theme::font_strong(theme::SIZE_BODY)),
                        )
                        .truncate(),
                    );
                    if ui.add(widgets::quiet("Abrir")).clicked() {
                        self.ask = Some(Ask::Attendance(id));
                    }
                    if ui
                        .add_enabled(!closed, widgets::quiet("Desligar"))
                        .clicked()
                    {
                        ed.saiop_id = None;
                        self.link_names.attendance = None;
                    }
                });
            } else if !closed {
                if let Some((id, name)) = self.attendance_picker.show(
                    ui,
                    store,
                    PickKind::Attendance,
                    "Buscar por referência, assunto ou responsável",
                ) {
                    ed.saiop_id = Some(id);
                    self.link_names.attendance = Some(name);
                }
            } else {
                widgets::small_muted(ui, "Nenhum atendimento ligado.");
            }
            ui.add_space(S1);
            // Tarefa
            widgets::field_label(ui, "Tarefa");
            if let Some(id) = ed.task_id {
                let name = self
                    .link_names
                    .task
                    .clone()
                    .unwrap_or_else(|| "Tarefa".to_owned());
                ui.horizontal(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new(name).font(theme::font_strong(theme::SIZE_BODY)),
                        )
                        .truncate(),
                    );
                    if ui.add(widgets::quiet("Abrir")).clicked() {
                        self.ask = Some(Ask::Task(id));
                    }
                    if ui
                        .add_enabled(!closed, widgets::quiet("Desligar"))
                        .clicked()
                    {
                        ed.task_id = None;
                        self.link_names.task = None;
                    }
                });
            } else if !closed {
                if ui
                    .add(widgets::secondary("Criar tarefa de devolução"))
                    .on_hover_text("Cria uma tarefa com prazo no dia do fim previsto e a liga a este uso. O uso é salvo antes, se tiver alterações.")
                    .clicked()
                {
                    *action = Some(UseAction::CreateTask);
                }
                if let Some((id, name)) = self.task_picker.show(
                    ui,
                    store,
                    PickKind::Task,
                    "Ou buscar uma tarefa que já existe",
                ) {
                    ed.task_id = Some(id);
                    self.link_names.task = Some(name);
                }
            } else {
                widgets::small_muted(ui, "Nenhuma tarefa ligada.");
            }
        });
        let _ = data;
    }

    /// What the footer of the ficha asked for.
    fn run_use_action(
        &mut self,
        store: &mut Store,
        data: &Data,
        ed: ResourceUse,
        action: UseAction,
    ) {
        let now = data.now.clone();
        match action {
            UseAction::Close => self.close_ficha(),
            UseAction::Revert => {
                // What is saved NOW (another device may have changed it
                // since the ficha read it), on its current version.
                let current = self.use_saved.as_ref().and_then(|saved| {
                    store
                        .list_resource_uses()
                        .ok()
                        .and_then(|list| list.into_iter().find(|u| u.uid == saved.uid))
                        .filter(|_| !saved.uid.is_empty())
                });
                match current {
                    Some(current) => {
                        self.load_use(store, current);
                        self.focus_first = false;
                    }
                    None => {
                        if let Some(saved) = self.use_saved.clone() {
                            self.form = UseForm::from_use(&saved);
                            self.refresh_link_names(store, &saved);
                            self.use_editor = Some(saved);
                        }
                    }
                }
                self.returning = false;
                self.use_error.clear();
            }
            UseAction::Delete => {
                self.confirm_delete_use = false;
                // Changed elsewhere since the ficha read it (whatever its
                // number): nothing is deleted.
                let version = match self.use_check(store, &ed) {
                    Ok(version) => version,
                    Err(meta) => {
                        self.use_error = error_sentence(
                            &crate::edit_check::changed_before_delete(
                                "este uso foi alterado",
                                &meta,
                                &store.active_actor(),
                                "Use “Descartar alterações” para ver o uso como está salvo agora e decida de novo.",
                            ),
                            "apagar o uso",
                        );
                        return;
                    }
                };
                match store.delete_resource_use(&ed.uid, version) {
                    Ok(()) => {
                        self.close_ficha();
                        self.changed = true;
                        self.set_notice(
                            "Uso movido para a Lixeira. Para restaurar, use Ajustes ▸ Lixeira.",
                            false,
                        );
                    }
                    Err(e) => {
                        self.use_error = error_sentence(&e.to_string(), "apagar o uso");
                    }
                }
            }
            UseAction::Save | UseAction::Reserve => {
                self.save_use_as(store, &now, None);
            }
            UseAction::StartNow => {
                let mut item = ed;
                self.form.apply(&mut item);
                item.status = UseStatus::InUse;
                item.returned_at = None;
                if item.start.as_str() > now.as_str() || item.start.starts_with('T') {
                    item.start = now.clone();
                }
                if item.end.as_str() <= item.start.as_str() {
                    if let Ok(start) = parse_moment(&item.start) {
                        item.end = resources::format_moment(start + Duration::hours(1));
                    }
                }
                self.save_use_as(store, &now, Some(item));
            }
            UseAction::CancelReservation => {
                let mut item = ed;
                item.status = UseStatus::Cancelled;
                self.save_use_as(store, &now, Some(item));
            }
            UseAction::Reopen => {
                let mut item = ed;
                item.status = if item.status == UseStatus::Returned {
                    UseStatus::InUse
                } else {
                    UseStatus::Reserved
                };
                item.returned_at = None;
                self.save_use_as(store, &now, Some(item));
            }
            UseAction::BeginReturn => {
                self.returning = true;
                self.form.returned_date = moment_date(&now);
                self.form.returned_time = moment_time(&now);
                self.use_error.clear();
            }
            UseAction::EndReturn => {
                self.returning = false;
                self.use_error.clear();
            }
            UseAction::ConfirmReturn => {
                let mut item = ed;
                item.status = UseStatus::Returned;
                self.form.apply(&mut item);
                if self.save_use_as(store, &now, Some(item)) {
                    self.returning = false;
                }
            }
            UseAction::Extend => self.focus_end = true,
            UseAction::CreateTask => self.create_return_task(store, data),
        }
    }

    /// "Salvar" and its variants: writes `replace` (or the ficha's use) and
    /// reloads it as saved. On refusal the sentence is shown in the ficha and
    /// the edit stays as it was.
    fn save_use_as(&mut self, store: &mut Store, _now: &str, replace: Option<ResourceUse>) -> bool {
        let Some(item) = replace.or_else(|| self.use_editor.clone()) else {
            return false;
        };
        if let Some(problem) = time_problem(&item) {
            self.use_error = problem.to_owned();
            return false;
        }
        let was_new = item.uid.is_empty();
        let status = item.status;
        let version = match self.use_version_now(store, &item) {
            Ok(version) => version,
            Err(text) => {
                self.use_error = text;
                return false;
            }
        };
        match store.save_resource_use(&item, version) {
            Ok(uid) => {
                self.changed = true;
                let text = match (was_new, status) {
                    (true, UseStatus::InUse) => "Uso registrado.",
                    (true, _) => "Reserva feita.",
                    (false, UseStatus::InUse) => "Uso salvo.",
                    (false, UseStatus::Returned) => "Devolução registrada.",
                    (false, UseStatus::Cancelled) => "Reserva cancelada.",
                    (false, UseStatus::Reserved) => "Reserva salva.",
                };
                let reloaded = store
                    .list_resource_uses()
                    .ok()
                    .and_then(|list| list.into_iter().find(|u| u.uid == uid));
                match reloaded {
                    Some(saved) => self.load_use(store, saved),
                    None => self.close_ficha(),
                }
                self.focus_first = false;
                self.set_notice(text, false);
                true
            }
            Err(e) => {
                self.use_error = error_sentence(&e.to_string(), "salvar o uso");
                false
            }
        }
    }

    /// "Criar tarefa de devolução": a task due on the day of the expected
    /// end, linked to the document of the use when there is one.
    fn create_return_task(&mut self, store: &mut Store, data: &Data) {
        let Some(mut item) = self.use_editor.clone() else {
            return;
        };
        if item.task_id.is_some() {
            return;
        }
        // Unsaved edits are saved first; they are never discarded.
        if item.uid.is_empty() || self.dirty() {
            if !self.save_use_as(store, &data.now, None) {
                return;
            }
            match self.use_editor.clone() {
                Some(saved) => item = saved,
                None => return,
            }
        }
        // The use is written again with its task: the use saved now must be
        // the one the ficha read (the version alone never proves it), or the
        // ficha's copy would go over an edit made elsewhere. Checked before
        // the task is made, so a refusal leaves nothing behind.
        let version = match self.use_check(store, &item) {
            Ok(version) => version,
            Err(meta) => {
                self.use_error = error_sentence(
                    &crate::edit_check::changed_then(
                        "este uso foi alterado",
                        &meta,
                        &store.active_actor(),
                        "Nada foi gravado e nenhuma tarefa foi criada.",
                        "Use “Descartar alterações” para ver o uso como está salvo agora e peça a tarefa de devolução de novo, se ainda for o caso.",
                    ),
                    "criar a tarefa de devolução",
                );
                return;
            }
        };
        let name = data.name(&item.resource_uid).to_owned();
        let mut task = match item.document_id {
            Some(id) => Task::new(id),
            None => Task::standalone(),
        };
        task.title = format!("Devolução: {name} — {}", item.who.trim());
        task.action = "acompanhar".to_owned();
        task.due_date = moment_date(&item.end);
        let title = task.title.clone();
        // A task made by an earlier click whose link failed is reused.
        let again = self.pending_task.take().and_then(|(uid, id)| {
            let alive = store
                .list_tasks()
                .is_ok_and(|all| all.iter().any(|t| t.id == id));
            (uid == item.uid && alive).then_some(id)
        });
        let made = match again {
            Some(id) => Ok(id),
            None => store.save_task(&task),
        };
        match made {
            Ok(id) => {
                item.task_id = Some(id);
                match store.save_resource_use(&item, version) {
                    Ok(uid) => {
                        let reloaded = store
                            .list_resource_uses()
                            .ok()
                            .and_then(|list| list.into_iter().find(|u| u.uid == uid));
                        if let Some(saved) = reloaded {
                            self.load_use(store, saved);
                            self.focus_first = false;
                        }
                        self.changed = true;
                        self.toast = Some(format!("Tarefa criada: {title}"));
                    }
                    Err(e) => {
                        // Not linked: the task made a moment ago is taken
                        // back, so a second click does not make a second
                        // one. If it cannot be taken back, it is kept for
                        // the next click, which only retries the link.
                        let target = crate::trash::Target {
                            kind: crate::trash::Kind::Task,
                            id,
                        };
                        if store.trash_item(target.clone()).is_ok() {
                            let _ = store.purge_trash_item(target);
                        } else {
                            self.pending_task = Some((item.uid.clone(), id));
                        }
                        self.use_error = error_sentence(&e.to_string(), "ligar a tarefa ao uso");
                    }
                }
            }
            Err(e) => {
                self.use_error = error_sentence(&e.to_string(), "criar a tarefa");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The ficha of a resource

/// What the footer of the ficha of a resource asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ResourceAction {
    Save,
    ToggleStatus,
    Revert,
    Close,
    ConfirmDelete,
    Reserve,
}

impl ResourcesPanel {
    fn resource_ficha(&mut self, ui: &mut egui::Ui, store: &mut Store, data: &Data) {
        let Some(mut ed) = self.res_editor.clone() else {
            return;
        };
        let p = c();
        let is_dirty = self.dirty();
        let new = ed.uid.is_empty();
        let mut action: Option<ResourceAction> = None;
        let width = FICHA_WIDTH.min(ui.available_width() * 0.62);
        let has_uses = data.uses.iter().any(|u| u.resource_uid == ed.uid);
        let taken = taken_now(&data.uses, &ed.uid, &data.now);

        egui::Panel::right("resources-ficha")
            .exact_size(width)
            .resizable(false)
            .frame(egui::Frame::new().fill(p.surface))
            .show(ui, |ui| {
                // ---- Footer ---------------------------------------------------
                egui::Panel::bottom("resources-ficha-foot")
                    .frame(
                        egui::Frame::new()
                            .fill(p.surface)
                            .inner_margin(egui::Margin::symmetric(16, 10)),
                    )
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = S2;
                        if self.confirm_delete_res && !new {
                            let (fg, bg) = Tone::Warn.colors();
                            egui::Frame::new()
                                .fill(bg)
                                .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                                .inner_margin(egui::Margin::symmetric(12, 8))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(format!(
                                                "Apagar de vez “{}”? Ele não vai para a Lixeira.",
                                                ed.name.trim()
                                            ))
                                            .color(fg),
                                        )
                                        .wrap(),
                                    );
                                    ui.horizontal(|ui| {
                                        if ui.add(widgets::danger("Apagar de vez")).clicked() {
                                            action = Some(ResourceAction::ConfirmDelete);
                                        }
                                        if ui.add(widgets::secondary("Cancelar")).clicked() {
                                            self.confirm_delete_res = false;
                                        }
                                    });
                                });
                        }
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .add_enabled(is_dirty || new, widgets::primary("Salvar"))
                                .clicked()
                            {
                                action = Some(ResourceAction::Save);
                            }
                            if !new {
                                let (label, hint) = if ed.status == ResourceStatus::Active {
                                    (
                                        "Marcar como fora de uso",
                                        "O recurso deixa de aceitar reservas novas. Os usos que já existem continuam.",
                                    )
                                } else {
                                    ("Voltar a usar", "O recurso volta a aceitar reservas.")
                                };
                                if ui
                                    .add_enabled(!is_dirty, widgets::secondary(label))
                                    .on_hover_text(hint)
                                    .on_disabled_hover_text(
                                        "Salve ou descarte as alterações antes.",
                                    )
                                    .clicked()
                                {
                                    action = Some(ResourceAction::ToggleStatus);
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui
                                .add_enabled(is_dirty, widgets::quiet("Descartar alterações"))
                                .clicked()
                            {
                                action = Some(ResourceAction::Revert);
                            }
                            if !new && !has_uses {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(!is_dirty, widgets::danger("Apagar de vez…"))
                                            .on_hover_text("Apaga o recurso sem passar pela Lixeira. Só é possível porque ele não tem nenhum uso.")
                                            .on_disabled_hover_text("Salve ou descarte as alterações antes de apagar.")
                                            .clicked()
                                        {
                                            self.confirm_delete_res = true;
                                        }
                                    },
                                );
                            }
                        });
                    });

                // ---- Header ------------------------------------------------------
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(16, 12))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = S2;
                        ui.horizontal(|ui| {
                            let reserve = 40.0 + if is_dirty { 90.0 } else { 0.0 };
                            ui.scope(|ui| {
                                ui.set_max_width((ui.available_width() - reserve).max(80.0));
                                let title = if new || ed.name.trim().is_empty() {
                                    "Novo recurso".to_owned()
                                } else {
                                    ed.name.trim().to_owned()
                                };
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(title).font(theme::font_strong(17.0)),
                                    )
                                    .truncate(),
                                );
                            });
                            if is_dirty {
                                widgets::pill(ui, "não salvo", Tone::Warn);
                            }
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui
                                    .add_enabled_ui(!is_dirty, |ui| {
                                        widgets::icon_button(ui, icon::CLOSE, "Fechar ficha")
                                    })
                                    .inner
                                    .on_disabled_hover_text(
                                        "Salve ou descarte as alterações antes de fechar.",
                                    )
                                    .clicked()
                                {
                                    action = Some(ResourceAction::Close);
                                }
                            });
                        });
                        if !new {
                            ui.horizontal_wrapped(|ui| {
                                widgets::pill(
                                    ui,
                                    ed.status.label(),
                                    if ed.status == ResourceStatus::Active {
                                        Tone::Ok
                                    } else {
                                        Tone::Neutral
                                    },
                                );
                                if ed.status == ResourceStatus::Active {
                                    widgets::pill(
                                        ui,
                                        format!("em uso agora: {taken} de {}", ed.quantity),
                                        if taken > 0 { Tone::Violet } else { Tone::Neutral },
                                    );
                                }
                            });
                        }
                    });

                // ---- Form ------------------------------------------------------
                egui::ScrollArea::vertical()
                    .id_salt("resources-resource-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin::symmetric(16, 0))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = S2;
                                self.resource_form(ui, data, &mut ed, is_dirty, &mut action);
                                ui.add_space(S4);
                            });
                    });
            });

        self.res_editor = Some(ed.clone());
        let Some(action) = action else {
            return;
        };
        match action {
            ResourceAction::Close => self.close_ficha(),
            ResourceAction::Revert => {
                // What is saved NOW, on its current version.
                let current = self.res_saved.as_ref().and_then(|saved| {
                    store
                        .list_resources()
                        .ok()
                        .and_then(|list| list.into_iter().find(|r| r.uid == saved.uid))
                        .filter(|_| !saved.uid.is_empty())
                });
                match current {
                    Some(current) => {
                        self.load_resource(store, current);
                        self.focus_first = false;
                    }
                    None => self.res_editor = self.res_saved.clone(),
                }
                self.res_error.clear();
            }
            ResourceAction::Save => self.save_resource(store, None),
            ResourceAction::ToggleStatus => {
                let mut item = ed;
                item.status = match item.status {
                    ResourceStatus::Active => ResourceStatus::Inactive,
                    ResourceStatus::Inactive => ResourceStatus::Active,
                };
                self.save_resource(store, Some(item));
            }
            ResourceAction::ConfirmDelete => self.delete_resource_now(store, &ed),
            ResourceAction::Reserve => {
                if let Err(why) = self.new_use(store, Some(&ed.uid), None, None) {
                    self.set_notice(why, true);
                }
            }
        }
    }

    fn resource_form(
        &mut self,
        ui: &mut egui::Ui,
        data: &Data,
        ed: &mut Resource,
        is_dirty: bool,
        action: &mut Option<ResourceAction>,
    ) {
        if !self.res_error.is_empty() {
            let text = self.res_error.clone();
            if notice_line(ui, &text, Tone::Danger) {
                self.res_error.clear();
            }
        }
        form_section(ui, "Identificação do recurso", |ui| {
            labeled(ui, "Nome", |ui| {
                let field = ui.add(
                    egui::TextEdit::singleline(&mut ed.name)
                        .desired_width(f32::INFINITY)
                        .hint_text("O que é e, se ajudar, qual"),
                );
                if std::mem::take(&mut self.focus_first) {
                    field.request_focus();
                }
                widgets::small_muted(
                    ui,
                    "Por exemplo: Sala de reuniões do 2º andar, Carro oficial, Chave do arquivo.",
                );
            });
            labeled(ui, "Quantidade", |ui| {
                ui.add(
                    egui::DragValue::new(&mut ed.quantity)
                        .range(1..=resources::MAX_QUANTITY)
                        .speed(0.2),
                )
                .on_hover_text(
                    "Quantas unidades existem. Uma sala é 1; cadeiras empilháveis podem ser 40.",
                );
            });
            labeled(ui, "Onde fica", |ui| {
                ui.add(egui::TextEdit::singleline(&mut ed.location).desired_width(f32::INFINITY));
            });
            labeled(ui, "Identificação", |ui| {
                ui.add(
                    egui::TextEdit::singleline(&mut ed.identification)
                        .desired_width(f32::INFINITY)
                        .hint_text("Tombo, patrimônio, ISBN…"),
                );
            });
        });
        form_section(ui, "Observações", |ui| {
            ui.add(
                egui::TextEdit::multiline(&mut ed.notes)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY),
            );
        });

        if ed.uid.is_empty() {
            return;
        }
        // The next uses of this resource, and the way to reserve it.
        form_section(ui, "Próximos usos", |ui| {
            if ed.status == ResourceStatus::Active
                && ui
                    .add_enabled(!is_dirty, widgets::secondary("Reservar…"))
                    .on_hover_text("Abre um uso novo deste recurso.")
                    .on_disabled_hover_text("Salve ou descarte as alterações antes de reservar.")
                    .clicked()
            {
                *action = Some(ResourceAction::Reserve);
            }
            let upcoming: Vec<&ResourceUse> = data
                .uses
                .iter()
                .filter(|u| u.resource_uid == ed.uid)
                .filter(|u| matches!(u.status, UseStatus::Reserved | UseStatus::InUse))
                .take(8)
                .collect();
            if upcoming.is_empty() {
                widgets::small_muted(ui, "Nenhum uso reservado ou em andamento.");
                return;
            }
            list_box(ui, |ui| {
                for item in upcoming {
                    let (label, tone) = status_pill(item, &data.now);
                    let clicked = pick_row(ui, ("res-next", item.uid.as_str()), false, 12, |ui| {
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new(period_text(&item.start, &item.end))
                                        .font(theme::font_strong(theme::SIZE_BODY)),
                                )
                                .truncate(),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    widgets::pill(ui, label, tone);
                                },
                            );
                        });
                        let who = item.who.trim();
                        let text = if item.quantity > 1 {
                            format!("{who} · × {}", item.quantity)
                        } else {
                            who.to_owned()
                        };
                        ui.add(
                            egui::Label::new(
                                RichText::new(text).size(theme::SIZE_SMALL).color(c().muted),
                            )
                            .truncate(),
                        );
                    })
                    .clicked();
                    if clicked {
                        self.pending_open_use = Some(item.uid.clone());
                    }
                }
            });
        });
    }

    /// The version a save of the ficha's use goes on. The version alone
    /// never proves that nobody else changed it (two devices that saved it
    /// the same number of times reach the same number with different
    /// contents): the use saved now is compared with what the ficha read.
    /// The same (only the version moved): its current version. Another
    /// content: the refusal, and nothing is written.
    fn use_version_now(&self, store: &Store, item: &ResourceUse) -> Result<Option<i64>, String> {
        self.use_check(store, item).map_err(|meta| {
            error_sentence(
                &crate::edit_check::changed_since_read(
                    "este uso foi alterado",
                    &meta,
                    &store.active_actor(),
                    "Use “Descartar alterações” para ver o uso como está salvo agora e digite de novo o que mudou.",
                ),
                "salvar o uso",
            )
        })
    }

    /// The version a write over the ficha's use goes on: `Ok` with the
    /// current one when the use saved now says what the ficha read (or with
    /// the one held when there is nothing to compare: a new use, or one no
    /// longer saved, which the write then refuses); `Err` with who saved it
    /// when it changed elsewhere, whatever its number.
    fn use_check(
        &self,
        store: &Store,
        item: &ResourceUse,
    ) -> Result<Option<i64>, crate::intranet::VersionMeta> {
        let Some(read) = self
            .use_saved
            .as_ref()
            .filter(|read| !item.uid.is_empty() && read.uid == item.uid)
        else {
            return Ok(self.use_version);
        };
        let current = store
            .list_resource_uses()
            .ok()
            .and_then(|uses| uses.into_iter().find(|u| u.uid == item.uid));
        let Some(current) = current else {
            return Ok(self.use_version);
        };
        let meta = store
            .item_version(
                "resource_use",
                crate::work_templates::version_key(&item.uid),
            )
            .unwrap_or_default();
        if !current.same_content(read) {
            return Err(meta);
        }
        Ok(Some(meta.version))
    }

    /// The same for the ficha's resource (see [`Self::use_version_now`]).
    fn resource_version_now(&self, store: &Store, item: &Resource) -> Result<Option<i64>, String> {
        self.resource_check(store, item).map_err(|meta| {
            error_sentence(
                &crate::edit_check::changed_since_read(
                    "este recurso foi alterado",
                    &meta,
                    &store.active_actor(),
                    "Use “Descartar alterações” para ver o recurso como está salvo agora e digite de novo o que mudou.",
                ),
                "salvar o recurso",
            )
        })
    }

    /// The same as [`Self::use_check`] for the ficha's resource.
    fn resource_check(
        &self,
        store: &Store,
        item: &Resource,
    ) -> Result<Option<i64>, crate::intranet::VersionMeta> {
        let Some(read) = self
            .res_saved
            .as_ref()
            .filter(|read| !item.uid.is_empty() && read.uid == item.uid)
        else {
            return Ok(self.res_version);
        };
        let current = store
            .list_resources()
            .ok()
            .and_then(|all| all.into_iter().find(|r| r.uid == item.uid));
        let Some(current) = current else {
            return Ok(self.res_version);
        };
        let meta = store
            .item_version("resource", crate::work_templates::version_key(&item.uid))
            .unwrap_or_default();
        if !current.same_content(read) {
            return Err(meta);
        }
        Ok(Some(meta.version))
    }

    /// "Apagar" in the ficha of a resource, confirmed.
    fn delete_resource_now(&mut self, store: &mut Store, ed: &Resource) {
        self.confirm_delete_res = false;
        // Changed elsewhere since the ficha read it (whatever its number):
        // nothing is deleted, the person decides again on what is saved now.
        let version = match self.resource_check(store, ed) {
            Ok(version) => version,
            Err(meta) => {
                self.res_error = error_sentence(
                    &crate::edit_check::changed_before_delete(
                        "este recurso foi alterado",
                        &meta,
                        &store.active_actor(),
                        "Use “Descartar alterações” para ver o recurso como está salvo agora e decida de novo.",
                    ),
                    "apagar o recurso",
                );
                return;
            }
        };
        match store.delete_resource(&ed.uid, version) {
            Ok(()) => {
                let name = ed.name.trim().to_owned();
                self.close_ficha();
                self.changed = true;
                self.set_notice(format!("Recurso “{name}” apagado."), false);
            }
            Err(e) => {
                self.res_error = error_sentence(&e.to_string(), "apagar o recurso");
            }
        }
    }

    /// Writes `replace` (or the ficha's resource) and reloads it as saved.
    fn save_resource(&mut self, store: &mut Store, replace: Option<Resource>) {
        let Some(item) = replace.or_else(|| self.res_editor.clone()) else {
            return;
        };
        let was_new = item.uid.is_empty();
        let version = match self.resource_version_now(store, &item) {
            Ok(version) => version,
            Err(text) => {
                self.res_error = text;
                return;
            }
        };
        match store.save_resource(&item, version) {
            Ok(uid) => {
                self.changed = true;
                let reloaded = store
                    .list_resources()
                    .ok()
                    .and_then(|list| list.into_iter().find(|r| r.uid == uid));
                match reloaded {
                    Some(saved) => self.load_resource(store, saved),
                    None => self.close_ficha(),
                }
                self.focus_first = false;
                self.set_notice(
                    if was_new {
                        "Recurso cadastrado."
                    } else {
                        "Recurso salvo."
                    },
                    false,
                );
            }
            Err(e) => {
                self.res_error = error_sentence(&e.to_string(), "salvar o recurso");
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Pictures of the screens (development only)

/// Views of the area the picture tour takes (prefix `recursos-`).
#[cfg(feature = "shots")]
pub const SHOTS: &[&str] = &[
    "agora",
    "agora-filtros",
    "agora-antigos",
    "calendario",
    "calendario-dia",
    "cadastro",
    "uso-novo",
    "uso-em-uso",
    "uso-devolucao",
    "uso-atrasado",
    "uso-encerrado",
    "uso-choque",
    "uso-vinculos",
    "uso-vinculos-busca",
    "recurso",
    "recurso-novo",
    "vazio",
    "vazio-busca",
];

#[cfg(feature = "shots")]
impl ResourcesPanel {
    /// Puts the panel in the state called `view` (see `SHOTS`).
    pub fn shots_open(&mut self, store: &mut Store, view: &str) {
        let now = now_moment();
        let uses = store.list_resource_uses().unwrap_or_default();
        let resources = store.list_resources().unwrap_or_default();
        let by_name = |name: &str| {
            resources
                .iter()
                .find(|r| r.name == name)
                .map(|r| r.uid.clone())
                .unwrap_or_default()
        };
        match view {
            "agora-filtros" => {
                self.filters_open = true;
                self.filters.status = Some(UseStatus::Reserved);
            }
            "agora-antigos" => self.show_old = true,
            "calendario" => self.view = View::Calendar,
            "calendario-dia" => {
                self.view = View::Calendar;
                let day = (chrono::Local::now().date_naive() + Duration::days(2))
                    .format("%Y-%m-%d")
                    .to_string();
                if let Ok(date) = NaiveDate::parse_from_str(&day, "%Y-%m-%d") {
                    use chrono::Datelike;
                    self.cal_month = Some((date.year(), date.month()));
                }
                self.cal_day = day;
                self.cal_scroll = true;
            }
            "cadastro" => self.view = View::Register,
            "uso-novo" => {
                let _ = self.new_use(
                    store,
                    Some(&by_name("Sala de reuniões do 2º andar")),
                    None,
                    None,
                );
            }
            "uso-em-uso" => {
                if let Some(item) = uses
                    .iter()
                    .find(|u| u.status == UseStatus::InUse && !u.overdue_at(&now))
                {
                    self.load_use(store, item.clone());
                }
            }
            "uso-devolucao" | "uso-atrasado" => {
                if let Some(item) = uses.iter().find(|u| u.overdue_at(&now)) {
                    self.load_use(store, item.clone());
                    if view == "uso-devolucao" {
                        self.returning = true;
                        self.form.returned_date = moment_date(&now);
                        self.form.returned_time = moment_time(&now);
                    }
                }
            }
            "uso-encerrado" => {
                if let Some(item) = uses.iter().find(|u| u.status == UseStatus::Returned) {
                    self.load_use(store, item.clone());
                }
            }
            "uso-choque" => {
                // A real attempt: the library refuses it and says why.
                let today = chrono::Local::now().format("%Y-%m-%d").to_string();
                let _ = self.new_use(
                    store,
                    Some(&by_name("Sala de reuniões do 2º andar")),
                    None,
                    None,
                );
                if let Some(item) = self.use_editor.as_mut() {
                    item.who = "Servidor A".to_owned();
                    item.sector = "Setor Jurídico".to_owned();
                    item.purpose = "Reunião de alinhamento".to_owned();
                    item.start = format!("{today}T15:00");
                    item.end = format!("{today}T16:30");
                    self.form = UseForm::from_use(item);
                }
                self.save_use_as(store, &now, None);
            }
            "uso-vinculos" => {
                if let Some(item) = uses
                    .iter()
                    .find(|u| u.document_id.is_some() && u.task_id.is_some())
                {
                    self.load_use(store, item.clone());
                    self.shots_scroll_links = true;
                }
            }
            "uso-vinculos-busca" => {
                let _ = self.new_use(store, Some(&by_name("Auditório")), None, None);
                self.doc_picker.shots_query(store, "veículos");
                self.shots_scroll_links = true;
            }
            "recurso" => {
                let uid = by_name("Notebook de apresentações");
                let _ = self.focus_resource(store, &uid);
            }
            "recurso-novo" => self.new_resource(),
            "vazio" => self.shots_empty = true,
            "vazio-busca" => self.filters.query = "projetor jurídico".to_owned(),
            _ => {}
        }
    }
}

// ---------------------------------------------------------------------------
// Tests

#[cfg(test)]
mod tests {
    use super::*;

    fn resource(uid: &str, name: &str, quantity: u32) -> Resource {
        Resource {
            uid: uid.to_owned(),
            name: name.to_owned(),
            quantity,
            ..Default::default()
        }
    }

    fn item(
        uid: &str,
        resource_uid: &str,
        status: UseStatus,
        start: &str,
        end: &str,
    ) -> ResourceUse {
        ResourceUse {
            uid: uid.to_owned(),
            resource_uid: resource_uid.to_owned(),
            who: "Servidor B".to_owned(),
            sector: "Setor Jurídico".to_owned(),
            purpose: "Reunião".to_owned(),
            status,
            start: start.to_owned(),
            end: end.to_owned(),
            ..Default::default()
        }
    }

    fn day(d: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(2026, 11, d).unwrap()
    }

    const NOW: &str = "2026-11-10T14:10";

    #[test]
    fn uses_are_found_by_what_they_are_linked_to() {
        let mut a = item(
            "a",
            "r",
            UseStatus::Reserved,
            "2026-11-11T09:00",
            "2026-11-11T10:00",
        );
        a.document_id = Some(7);
        let mut b = item(
            "b",
            "r",
            UseStatus::Reserved,
            "2026-11-12T09:00",
            "2026-11-12T10:00",
        );
        b.saiop_id = Some(3);
        b.task_id = Some(9);
        let c = item(
            "c",
            "r",
            UseStatus::Reserved,
            "2026-11-13T09:00",
            "2026-11-13T10:00",
        );
        let all = vec![a, b, c];
        let ids = |link: UseLink| -> Vec<&str> {
            uses_linked_to(&all, &link)
                .into_iter()
                .map(|u| u.uid.as_str())
                .collect()
        };
        assert_eq!(ids(UseLink::Document(7)), ["a"]);
        assert_eq!(ids(UseLink::Attendance(3)), ["b"]);
        assert_eq!(ids(UseLink::Task(9)), ["b"]);
        assert!(ids(UseLink::Document(8)).is_empty());
    }

    #[test]
    fn the_period_shows_one_date_or_two() {
        assert_eq!(
            period_text("2026-11-10T14:00", "2026-11-10T16:00"),
            "10/11 14:00–16:00"
        );
        assert_eq!(
            period_text("2026-11-10T14:00", "2026-11-12T09:30"),
            "10/11 14:00 – 12/11 09:30"
        );
    }

    #[test]
    fn the_line_of_a_use_has_text_tone_and_situation() {
        let reserved = item(
            "a",
            "r",
            UseStatus::Reserved,
            "2026-11-11T09:00",
            "2026-11-11T10:30",
        );
        let (text, tone, label) = use_line("Projetor", &reserved, NOW);
        assert_eq!(text, "Projetor · Servidor B · 11/11 09:00–10:30");
        assert_eq!((tone, label.as_str()), (Tone::Info, "Reservado"));
        let late = item(
            "b",
            "r",
            UseStatus::InUse,
            "2026-11-09T09:00",
            "2026-11-10T09:00",
        );
        let (_, tone, label) = use_line("Projetor", &late, NOW);
        assert_eq!((tone, label.as_str()), (Tone::Danger, "Atrasado"));
        let out = item(
            "c",
            "r",
            UseStatus::InUse,
            "2026-11-10T09:00",
            "2026-11-10T18:00",
        );
        assert_eq!(use_line("Projetor", &out, NOW).2, "Em uso");
        let back = item(
            "d",
            "r",
            UseStatus::Returned,
            "2026-11-09T09:00",
            "2026-11-09T10:00",
        );
        assert_eq!(use_line("Projetor", &back, NOW).2, "Devolvido");
        let off = item(
            "e",
            "r",
            UseStatus::Cancelled,
            "2026-11-12T09:00",
            "2026-11-12T10:00",
        );
        assert_eq!(use_line("Projetor", &off, NOW).2, "Cancelado");
    }

    #[test]
    fn a_new_use_starts_at_the_next_half_hour_and_lasts_an_hour() {
        let at = |now: &str| default_times(now);
        assert_eq!(
            at("2026-11-10T14:10"),
            ("2026-11-10T14:30".to_owned(), "2026-11-10T15:30".to_owned())
        );
        assert_eq!(
            at("2026-11-10T14:30"),
            ("2026-11-10T15:00".to_owned(), "2026-11-10T16:00".to_owned())
        );
        assert_eq!(
            at("2026-11-10T23:45"),
            ("2026-11-11T00:00".to_owned(), "2026-11-11T01:00".to_owned())
        );
        // On another day the use starts at nine.
        assert_eq!(
            times_for_day("2026-11-12", NOW),
            ("2026-11-12T09:00".to_owned(), "2026-11-12T10:00".to_owned())
        );
        // Today it starts at the next half hour.
        assert_eq!(times_for_day("2026-11-10", NOW).0, "2026-11-10T14:30");
        // Late at night there is no such half hour today: nine o'clock.
        assert_eq!(
            times_for_day("2026-11-10", "2026-11-10T23:50").0,
            "2026-11-10T09:00"
        );
    }

    #[test]
    fn view_one_is_grouped_into_late_in_use_today_and_next_days() {
        let overdue = item(
            "overdue",
            "r",
            UseStatus::InUse,
            "2026-11-08T09:00",
            "2026-11-09T17:00",
        );
        let in_use = item(
            "in-use",
            "r",
            UseStatus::InUse,
            "2026-11-10T12:00",
            "2026-11-10T18:00",
        );
        let today = item(
            "today",
            "r",
            UseStatus::Reserved,
            "2026-11-10T16:00",
            "2026-11-10T17:00",
        );
        let ongoing = item(
            "ongoing",
            "r",
            UseStatus::Reserved,
            "2026-11-09T09:00",
            "2026-11-12T17:00",
        );
        let next = item(
            "next",
            "r",
            UseStatus::Reserved,
            "2026-11-12T09:00",
            "2026-11-12T10:00",
        );
        let edge = item(
            "edge",
            "r",
            UseStatus::Reserved,
            "2026-11-24T09:00",
            "2026-11-24T10:00",
        );
        let later = item(
            "later",
            "r",
            UseStatus::Reserved,
            "2026-11-25T09:00",
            "2026-11-25T10:00",
        );
        let missed = item(
            "missed",
            "r",
            UseStatus::Reserved,
            "2026-11-05T09:00",
            "2026-11-05T10:00",
        );
        let returned = item(
            "returned",
            "r",
            UseStatus::Returned,
            "2026-11-04T09:00",
            "2026-11-04T10:00",
        );
        let cancelled = item(
            "cancelled",
            "r",
            UseStatus::Cancelled,
            "2026-11-11T09:00",
            "2026-11-11T10:00",
        );
        let all = [
            &overdue, &in_use, &today, &ongoing, &next, &edge, &later, &missed, &returned,
            &cancelled,
        ];
        let groups = group_uses(&all, day(10), NOW);
        let ids = |list: &Vec<&ResourceUse>| -> Vec<String> {
            list.iter().map(|u| u.uid.clone()).collect()
        };
        assert_eq!(ids(&groups.overdue), ["overdue"]);
        assert_eq!(ids(&groups.in_use), ["in-use"]);
        assert_eq!(ids(&groups.today), ["today", "ongoing"]);
        assert_eq!(ids(&groups.next_days), ["next", "edge"]);
        assert_eq!(ids(&groups.later), ["later"]);
        // Most recent first; a reservation that passed unused is over too.
        assert_eq!(ids(&groups.older), ["cancelled", "missed", "returned"]);
        assert_eq!(groups.current(), 7);
    }

    #[test]
    fn filters_match_by_text_place_situation_period_and_resource() {
        let mut room = resource("sala", "Sala de reuniões", 1);
        room.location = "2º andar, bloco A".into();
        let mut projector = resource("proj", "Projetor", 1);
        projector.identification = "PAT-0042".into();
        let a = item(
            "a",
            "sala",
            UseStatus::Reserved,
            "2026-11-11T09:00",
            "2026-11-11T10:00",
        );
        let mut b = item(
            "b",
            "proj",
            UseStatus::InUse,
            "2026-11-09T09:00",
            "2026-11-12T10:00",
        );
        b.who = "Servidora Ávila".into();
        b.purpose = "Evento de capacitação".into();
        let f = |filters: &Filters, u: &ResourceUse, r: &Resource| use_matches(u, Some(r), filters);

        let none = Filters::default();
        assert!(f(&none, &a, &room) && f(&none, &b, &projector));

        let text = Filters {
            query: "reuniao".into(),
            ..Default::default()
        };
        assert!(f(&text, &a, &room), "accents are ignored: name");
        assert!(!f(&text, &b, &projector));
        let who = Filters {
            query: "avila".into(),
            ..Default::default()
        };
        assert!(f(&who, &b, &projector) && !f(&who, &a, &room));
        let purpose = Filters {
            query: "capacitacao evento".into(),
            ..Default::default()
        };
        assert!(f(&purpose, &b, &projector), "every word, any order");
        let sector = Filters {
            query: "juridico".into(),
            ..Default::default()
        };
        assert!(f(&sector, &a, &room));

        // Where it is kept and its identification are searched too.
        let place = Filters {
            query: "bloco".into(),
            ..Default::default()
        };
        assert!(f(&place, &a, &room) && !f(&place, &b, &projector));
        let tag = Filters {
            query: "pat-0042".into(),
            ..Default::default()
        };
        assert!(f(&tag, &b, &projector) && !f(&tag, &a, &room));
        let status = Filters {
            status: Some(UseStatus::InUse),
            ..Default::default()
        };
        assert!(f(&status, &b, &projector) && !f(&status, &a, &room));
        let resource_only = Filters {
            resource: "proj".into(),
            ..Default::default()
        };
        assert!(f(&resource_only, &b, &projector) && !f(&resource_only, &a, &room));

        // The period must touch the days chosen.
        let period = Filters {
            from: "2026-11-12".into(),
            to: "2026-11-12".into(),
            ..Default::default()
        };
        assert!(f(&period, &b, &projector), "crosses the 12th");
        assert!(!f(&period, &a, &room));
        let before = Filters {
            to: "2026-11-08".into(),
            ..Default::default()
        };
        assert!(!f(&before, &a, &room) && !f(&before, &b, &projector));
        assert!(Filters {
            query: "x".into(),
            ..Default::default()
        }
        .active());
        assert!(!none.active());
    }

    #[test]
    fn the_calendar_puts_a_use_on_every_day_it_touches() {
        let one = item(
            "one",
            "r",
            UseStatus::Reserved,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let loan = item(
            "loan",
            "r",
            UseStatus::Reserved,
            "2026-11-11T09:00",
            "2026-11-13T17:00",
        );
        let midnight = item(
            "midnight",
            "r",
            UseStatus::Reserved,
            "2026-11-14T20:00",
            "2026-11-15T00:00",
        );
        let other = item(
            "other",
            "s",
            UseStatus::Reserved,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let cancelled = item(
            "off",
            "r",
            UseStatus::Cancelled,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let all = vec![one, loan, midnight, other, cancelled];
        let days = uses_by_day(&all, "r", day(1), day(30));
        let on = |d: u32| -> Vec<&str> {
            days.get(&format!("2026-11-{d:02}"))
                .map(|v| v.iter().map(|u| u.uid.as_str()).collect())
                .unwrap_or_default()
        };
        assert_eq!(on(10), ["one"]);
        assert_eq!(on(11), ["loan"]);
        assert_eq!(on(13), ["loan"]);
        assert!(on(14).contains(&"midnight"));
        assert!(on(15).is_empty(), "ends at midnight sharp");
        // All the resources: the other one too.
        let everything = uses_by_day(&all, "", day(10), day(10));
        assert_eq!(everything["2026-11-10"].len(), 2);
        // A window that cuts the loan.
        let cut = uses_by_day(&all, "r", day(12), day(12));
        assert_eq!(cut["2026-11-12"][0].uid, "loan");
        assert_eq!(cut.len(), 1);
    }

    #[test]
    fn the_day_of_a_resource_lists_the_other_uses_in_order() {
        let a = item(
            "a",
            "r",
            UseStatus::Reserved,
            "2026-11-10T15:00",
            "2026-11-10T16:00",
        );
        let b = item(
            "b",
            "r",
            UseStatus::Reserved,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let mine = item(
            "mine",
            "r",
            UseStatus::Reserved,
            "2026-11-10T11:00",
            "2026-11-10T12:00",
        );
        let other_day = item(
            "d",
            "r",
            UseStatus::Reserved,
            "2026-11-11T09:00",
            "2026-11-11T10:00",
        );
        let other_resource = item(
            "o",
            "s",
            UseStatus::Reserved,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let back = item(
            "back",
            "r",
            UseStatus::Returned,
            "2026-11-10T08:00",
            "2026-11-10T08:30",
        );
        let night = item(
            "night",
            "r",
            UseStatus::InUse,
            "2026-11-09T22:00",
            "2026-11-10T01:00",
        );
        let all = vec![a, b, mine, other_day, other_resource, back, night];
        let list = day_occupation(&all, "r", "mine", "2026-11-10", NOW);
        let ids: Vec<&str> = list.iter().map(|u| u.uid.as_str()).collect();
        // The one in use since last night is still out (until now).
        assert_eq!(ids, ["night", "b", "a"]);
    }

    #[test]
    fn what_is_out_now_counts_uses_in_use_and_reserved_ones_whose_time_has_come() {
        let mut two = item(
            "a",
            "r",
            UseStatus::Reserved,
            "2026-11-10T14:00",
            "2026-11-10T16:00",
        );
        two.quantity = 2;
        let late = item(
            "b",
            "r",
            UseStatus::InUse,
            "2026-11-08T09:00",
            "2026-11-09T09:00",
        );
        let future = item(
            "c",
            "r",
            UseStatus::Reserved,
            "2026-11-10T16:00",
            "2026-11-10T17:00",
        );
        let back = item(
            "d",
            "r",
            UseStatus::Returned,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        let other = item(
            "e",
            "s",
            UseStatus::InUse,
            "2026-11-10T09:00",
            "2026-11-10T18:00",
        );
        let all = vec![two, late, future, back, other];
        assert_eq!(taken_now(&all, "r", NOW), 3);
        assert_eq!(taken_now(&all, "s", NOW), 1);
        assert_eq!(taken_now(&all, "x", NOW), 0);
    }

    #[test]
    fn typed_times_become_a_moment_and_wrong_ones_are_named() {
        let mut u = item("a", "r", UseStatus::Reserved, "", "");
        let mut form = UseForm {
            start_date: "2026-11-10".into(),
            start_time: "09:00".into(),
            end_date: "2026-11-10".into(),
            end_time: "10:30".into(),
            ..Default::default()
        };
        form.apply(&mut u);
        assert_eq!(u.start, "2026-11-10T09:00");
        assert_eq!(u.end, "2026-11-10T10:30");
        assert_eq!(time_problem(&u), None);
        assert_eq!(UseForm::from_use(&u), form);
        form.end_time = "9x".into();
        form.apply(&mut u);
        assert!(time_problem(&u).unwrap().contains("fim previsto"));
        form.start_date = "10/1".into();
        form.apply(&mut u);
        assert!(time_problem(&u).unwrap().contains("início"));
        // A return needs its own time.
        let mut returned = item(
            "b",
            "r",
            UseStatus::Returned,
            "2026-11-10T09:00",
            "2026-11-10T10:00",
        );
        assert!(time_problem(&returned).unwrap().contains("devolução"));
        returned.returned_at = Some("2026-11-10T09:40".into());
        assert_eq!(time_problem(&returned), None);
    }

    #[test]
    fn a_clash_reaches_the_person_without_its_marker() {
        let marked = format!(
            "{}O recurso “Projetor” já está reservado por Servidor B até 10/11/2026 16:00.",
            resources::HORARIO_OCUPADO
        );
        assert_eq!(
            error_sentence(&marked, "salvar o uso"),
            "O recurso “Projetor” já está reservado por Servidor B até 10/11/2026 16:00."
        );
        assert_eq!(
            error_sentence("disco cheio", "salvar o uso"),
            "Não foi possível salvar o uso: disco cheio"
        );
    }

    fn seeded_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        crate::shots_data::seed(&mut store).unwrap();
        (dir, store)
    }

    fn frame(panel: &mut ResourcesPanel, store: &mut Store, size: egui::Vec2) -> Option<Ask> {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..Default::default()
        };
        let mut ask = None;
        let mut output = ctx.run_ui(input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                ask = panel.show(ui, store);
            });
        });
        output.textures_delta.clear();
        ask
    }

    #[test]
    fn the_exported_list_is_the_csv_of_the_uses_shown_without_their_notes() {
        let (_dir, store) = seeded_store();
        let data = Data {
            now: now_moment(),
            today: chrono::Local::now().date_naive(),
            resources: store.list_resources().unwrap(),
            uses: store.list_resource_uses().unwrap(),
        };
        let mut shown: Vec<ResourceUse> = data
            .uses
            .iter()
            .filter(|u| u.document_id.is_some())
            .cloned()
            .collect();
        assert!(!shown.is_empty());
        shown[0].notes = "observação que não sai".into();
        let text = export_text(&store, &data, &shown);
        assert!(text.starts_with('\u{feff}'));
        assert_eq!(
            text.lines().count(),
            1 + shown.len(),
            "header and one row each"
        );
        assert!(
            text.contains("ORG-OFI-2026/00431"),
            "the linked document by number"
        );
        assert!(!text.contains("observação que não sai"));
    }

    #[test]
    fn every_view_and_ficha_draws_without_panicking_and_fits_the_window() {
        let (_dir, mut store) = seeded_store();
        let mut panel = ResourcesPanel::default();
        let small = egui::vec2(900.0, 560.0);
        for view in [View::Now, View::Calendar, View::Register] {
            panel.view = view;
            frame(&mut panel, &mut store, small);
        }
        // The ficha of a use, new, and of a resource.
        panel.view = View::Now;
        panel.key_new(&store);
        assert!(panel.use_editor.is_some());
        frame(&mut panel, &mut store, small);
        panel.close_ficha();
        panel.view = View::Register;
        panel.key_new(&store);
        assert!(panel.res_editor.is_some());
        frame(&mut panel, &mut store, small);
        assert!(!panel.dirty(), "a blank ficha is not unsaved work");
    }

    #[test]
    fn a_ficha_with_edits_cannot_be_replaced_and_a_clash_keeps_the_edit() {
        let (_dir, mut store) = seeded_store();
        let mut panel = ResourcesPanel::default();
        let room = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.name.starts_with("Sala de reuniões"))
            .unwrap();
        let held = store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.resource_uid == room.uid && u.status == UseStatus::Reserved)
            .unwrap();
        // The same slot as an existing reservation.
        panel.new_use(&store, Some(&room.uid), None, None).unwrap();
        {
            let editor = panel.use_editor.as_mut().unwrap();
            editor.who = "Servidor A".into();
            editor.start = held.start.clone();
            editor.end = held.end.clone();
        }
        assert!(panel.dirty());
        let now = now_moment();
        assert!(!panel.save_use_as(&mut store, &now, None));
        assert!(
            panel.use_error.contains("já está") && !panel.use_error.contains('['),
            "{}",
            panel.use_error
        );
        assert_eq!(panel.use_editor.as_ref().unwrap().who, "Servidor A");
        // Nothing replaces what is unsaved.
        assert!(panel.focus_use(&store, &held.uid).is_err());
        assert!(panel.new_use_linked(&store, UseLink::Document(1)).is_err());
        // Another time works.
        let editor = panel.use_editor.as_mut().unwrap();
        editor.start = "2030-01-10T09:00".into();
        editor.end = "2030-01-10T10:00".into();
        assert!(panel.save_use_as(&mut store, &now, None));
        assert!(panel.use_error.is_empty() && !panel.dirty());
    }

    #[test]
    fn a_new_use_can_be_born_linked_and_a_return_task_is_linked_back() {
        let (_dir, mut store) = seeded_store();
        let mut panel = ResourcesPanel::default();
        let document = store
            .list_documents("")
            .unwrap()
            .into_iter()
            .find(|d| d.document_number == "ORG-OFI-2026/00431")
            .unwrap();
        panel
            .new_use_linked(&store, UseLink::Document(document.id))
            .unwrap();
        let room = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Auditório")
            .unwrap();
        {
            let editor = panel.use_editor.as_mut().unwrap();
            assert_eq!(editor.document_id, Some(document.id));
            editor.resource_uid = room.uid.clone();
            editor.who = "Servidor C".into();
            editor.start = "2031-02-10T09:00".into();
            editor.end = "2031-02-10T11:00".into();
        }
        assert_eq!(
            panel.link_names.document.as_deref(),
            Some("ORG-OFI-2026/00431"),
            "the document is named when the ficha opens"
        );
        let data = Data {
            now: now_moment(),
            today: chrono::Local::now().date_naive(),
            resources: store.list_resources().unwrap(),
            uses: store.list_resource_uses().unwrap(),
        };
        panel.create_return_task(&mut store, &data);
        let saved = panel.use_editor.clone().unwrap();
        assert!(!saved.uid.is_empty() && !panel.dirty());
        let task = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| Some(t.id) == saved.task_id)
            .expect("the task exists and is linked");
        assert_eq!(task.title, "Devolução: Auditório — Servidor C");
        assert_eq!(task.due_date, "2031-02-10");
        assert_eq!(task.document_id, Some(document.id));
        assert!(panel.take_message().is_some() && panel.take_changed());
        assert_eq!(panel.link_names.task.as_deref(), Some(task.title.as_str()));
    }

    fn panel_with_a_saved_use(store: &mut Store) -> (ResourcesPanel, Data) {
        let mut panel = ResourcesPanel::default();
        panel.new_use(store, None, None, None).unwrap();
        let room = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Auditório")
            .unwrap();
        {
            let editor = panel.use_editor.as_mut().unwrap();
            editor.resource_uid = room.uid.clone();
            editor.who = "Servidor C".into();
            editor.start = "2031-02-10T09:00".into();
            editor.end = "2031-02-10T11:00".into();
        }
        panel.form.start_date = "2031-02-10".into();
        let now = now_moment();
        assert!(panel.save_use_as(store, &now, None), "{}", panel.use_error);
        let data = Data {
            now,
            today: chrono::Local::now().date_naive(),
            resources: store.list_resources().unwrap(),
            uses: store.list_resource_uses().unwrap(),
        };
        (panel, data)
    }

    /// Review 3, finding 1: the use and the resource were saved elsewhere
    /// and the exchange left them on the version the ficha holds. "Salvar"
    /// writes nothing over them; the typing stays. Only the version moving
    /// still saves.
    #[test]
    fn rev3_a_use_or_resource_changed_elsewhere_on_the_same_version_is_never_overwritten() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, _data) = panel_with_a_saved_use(&mut store);
        let uid = panel.use_editor.as_ref().unwrap().uid.clone();
        let held = panel.use_version.unwrap();
        let mut there = panel.use_saved.clone().unwrap();
        there.sector = "Setor de lá".into();
        store.save_resource_use(&there, Some(held)).unwrap();
        let reset = |store: &Store, kind: &str, uid: &str, version: i64| {
            store
                .conn
                .execute(
                    "UPDATE item_versions SET version=?1 WHERE kind=?2 AND item_id=?3",
                    rusqlite::params![version, kind, crate::work_templates::version_key(uid)],
                )
                .unwrap();
        };
        reset(&store, "resource_use", &uid, held);
        panel.use_editor.as_mut().unwrap().notes = "digitado".into();
        let now = now_moment();
        assert!(!panel.save_use_as(&mut store, &now, None));
        assert!(!panel.use_error.is_empty());
        let stored = store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.uid == uid)
            .unwrap();
        assert_eq!(stored.sector, "Setor de lá", "nothing written over it");
        assert_ne!(stored.notes, "digitado");
        assert_eq!(panel.use_editor.as_ref().unwrap().notes, "digitado");

        let room = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Auditório")
            .unwrap();
        panel.load_resource(&store, room.clone());
        let held = panel.res_version.unwrap();
        let mut there = room.clone();
        there.location = "Bloco de lá".into();
        store.save_resource(&there, Some(held)).unwrap();
        reset(&store, "resource", &room.uid, held);
        panel.res_editor.as_mut().unwrap().notes = "digitado".into();
        panel.save_resource(&mut store, None);
        assert!(!panel.res_error.is_empty());
        let stored = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.uid == room.uid)
            .unwrap();
        assert_eq!(stored.location, "Bloco de lá", "nothing written over it");
        assert_ne!(stored.notes, "digitado");

        // Only the version moved: saved.
        panel.load_resource(&store, stored.clone());
        let tx = store.conn.transaction().unwrap();
        crate::intranet::record_mutation(
            &tx,
            "CARLO",
            "resource",
            crate::work_templates::version_key(&room.uid),
            None,
            "teste",
            None,
            "",
        )
        .unwrap();
        tx.commit().unwrap();
        panel.res_editor.as_mut().unwrap().notes = "agora sim".into();
        panel.res_error.clear();
        panel.save_resource(&mut store, None);
        assert!(panel.res_error.is_empty(), "{}", panel.res_error);
        let stored = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.uid == room.uid)
            .unwrap();
        assert_eq!(stored.notes, "agora sim");
        assert_eq!(stored.location, "Bloco de lá");
    }

    #[test]
    fn a_return_task_that_cannot_be_linked_is_taken_back_and_never_duplicated() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let tasks_before = store.list_tasks().unwrap().len();
        // The use was deleted elsewhere after the ficha read it: the task
        // made a moment ago cannot be linked. (A wrong number alone no
        // longer does it: when the use saved now is the one the ficha read,
        // only the version moved and the link goes on the current one.)
        let read = panel.use_saved.clone().unwrap();
        store
            .delete_resource_use(&read.uid, panel.use_version)
            .unwrap();
        panel.create_return_task(&mut store, &data);
        assert!(!panel.use_error.is_empty(), "the error is shown");
        assert_eq!(
            store.list_tasks().unwrap().len(),
            tasks_before,
            "the task made a moment ago was taken back"
        );
        assert!(panel.pending_task.is_none());
        // Restored and saved again elsewhere (a use in the Lixeira is not
        // edited, F6c) and shown again: trying again makes exactly one.
        let kind = crate::trash::Kind::ResourceUse;
        let id = crate::trash::row_of_uid(&store.conn, kind, &read.uid)
            .unwrap()
            .unwrap();
        store
            .restore_item(crate::trash::Target { kind, id })
            .unwrap();
        let now = store
            .item_version(
                "resource_use",
                crate::work_templates::version_key(&read.uid),
            )
            .unwrap()
            .version;
        store.save_resource_use(&read, Some(now)).unwrap();
        let back = store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.uid == read.uid)
            .unwrap();
        panel.load_use(&store, back);
        panel.use_error.clear();
        panel.create_return_task(&mut store, &data);
        assert!(panel.use_error.is_empty(), "{}", panel.use_error);
        assert_eq!(store.list_tasks().unwrap().len(), tasks_before + 1);
        panel.create_return_task(&mut store, &data);
        assert_eq!(
            store.list_tasks().unwrap().len(),
            tasks_before + 1,
            "a linked use does not make another"
        );
    }

    #[test]
    fn a_return_being_typed_counts_as_unsaved_work() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, _data) = panel_with_a_saved_use(&mut store);
        assert!(!panel.dirty());
        panel.returning = true;
        assert!(panel.dirty(), "leaving would drop the typed time");
        panel.returning = false;
        assert!(!panel.dirty());
    }
}

#[cfg(test)]
mod proposal_tests {
    use super::*;
    use crate::model::ReservationProposal;

    fn resource(uid: &str, name: &str, quantity: u32, status: ResourceStatus) -> Resource {
        Resource {
            uid: uid.to_owned(),
            name: name.to_owned(),
            quantity,
            status,
            ..Default::default()
        }
    }

    fn register() -> Vec<Resource> {
        let active = ResourceStatus::Active;
        vec![
            resource("sala", "Sala de reuniões do 2º andar", 1, active),
            resource("aud", "Auditório", 1, active),
            resource("proj", "Projetor", 1, active),
            resource("note", "Notebook de apresentações", 2, active),
            resource("cad", "Cadeiras empilháveis", 40, active),
            resource("livro", "Manual de redação oficial", 3, active),
            resource("cam", "Câmera de vídeo", 1, ResourceStatus::Inactive),
        ]
    }

    fn uids<'a>(found: &[&'a Resource]) -> Vec<&'a str> {
        found.iter().map(|r| r.uid.as_str()).collect()
    }

    #[test]
    fn a_request_finds_the_resource_by_name_ignoring_accents_capitals_and_plural() {
        let register = register();
        assert_eq!(
            uids(&match_resources("sala de reuniões do 2º andar", &register)),
            ["sala"]
        );
        assert_eq!(
            uids(&match_resources("SALA DE REUNIAO DO 2º ANDAR", &register)),
            ["sala"]
        );
        assert_eq!(uids(&match_resources("auditório", &register)), ["aud"]);
        assert_eq!(uids(&match_resources("20 cadeiras", &register)), ["cad"]);
        assert_eq!(
            uids(&match_resources("2 (dois) projetores com tela", &register)),
            ["proj"]
        );
        assert_eq!(uids(&match_resources("um notebook", &register)), ["note"]);
    }

    #[test]
    fn a_request_with_nothing_in_the_register_finds_nothing() {
        let register = register();
        assert!(match_resources("veículo", &register).is_empty());
        assert!(match_resources("2 (dois) veículos, com motorista", &register).is_empty());
        assert!(match_resources("", &register).is_empty());
        // Small words and numbers alone never match anything.
        assert!(match_resources("de uma para o 20", &register).is_empty());
    }

    #[test]
    fn an_inactive_resource_is_never_offered() {
        let register = register();
        assert!(match_resources("câmera de vídeo", &register).is_empty());
    }

    #[test]
    fn two_rooms_both_match_the_word_sala() {
        let mut register = register();
        register.push(resource(
            "sala2",
            "Sala de treinamento",
            1,
            ResourceStatus::Active,
        ));
        let found = match_resources("uma sala", &register);
        assert_eq!(uids(&found), ["sala", "sala2"]);
        // The longer request still tells them apart.
        assert_eq!(
            uids(&match_resources("sala de treinamento", &register)),
            ["sala2"]
        );
    }

    fn proposal(
        what: &str,
        quantity: u32,
        start: Option<&str>,
        end: Option<&str>,
    ) -> ReservationProposal {
        ReservationProposal {
            id: "res1".into(),
            what: what.into(),
            what_fact: "f1".into(),
            quantity,
            start: start.map(str::to_owned),
            end: end.map(str::to_owned),
            purpose: "  Reunião de preparação ".into(),
            ..Default::default()
        }
    }

    fn held(uid: &str, resource_uid: &str, start: &str, end: &str) -> ResourceUse {
        ResourceUse {
            uid: uid.into(),
            resource_uid: resource_uid.into(),
            who: "Servidor B".into(),
            start: start.into(),
            end: end.into(),
            ..Default::default()
        }
    }

    const NOW: &str = "2031-02-09T08:00";
    const ROOM: &str = "sala de reuniões do 2º andar";

    #[test]
    fn a_free_slot_is_free_and_a_held_one_says_who_holds_it() {
        let register = register();
        let uses = vec![held("u1", "sala", "2031-02-10T14:00", "2031-02-10T17:00")];
        let free = check_reservation(
            &proposal(ROOM, 1, Some("2031-02-11T14:00"), Some("2031-02-11T17:00")),
            &register,
            &uses,
            NOW,
        );
        assert_eq!(
            free.availability,
            Availability::Free {
                resource: "Sala de reuniões do 2º andar".into()
            }
        );
        assert_eq!(free.resource_uid.as_deref(), Some("sala"));
        assert!(!free.end_assumed);
        let busy = check_reservation(
            &proposal(ROOM, 1, Some("2031-02-10T15:00"), Some("2031-02-10T16:00")),
            &register,
            &uses,
            NOW,
        );
        match busy.availability {
            Availability::Busy { resource, sentence } => {
                assert_eq!(resource, "Sala de reuniões do 2º andar");
                assert!(sentence.contains("Servidor B"), "{sentence}");
                assert!(sentence.contains("17:00"), "{sentence}");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn without_an_end_the_check_assumes_one_hour_and_says_so() {
        let register = register();
        let uses = vec![held("u1", "sala", "2031-02-10T15:30", "2031-02-10T17:00")];
        let answer = check_reservation(
            &proposal(ROOM, 1, Some("2031-02-10T14:00"), None),
            &register,
            &uses,
            NOW,
        );
        assert!(answer.end_assumed);
        assert!(
            matches!(answer.availability, Availability::Free { .. }),
            "14:00 to 15:00 does not touch 15:30"
        );
        let later = check_reservation(
            &proposal(ROOM, 1, Some("2031-02-10T15:00"), None),
            &register,
            &uses,
            NOW,
        );
        assert!(matches!(later.availability, Availability::Busy { .. }));
    }

    #[test]
    fn several_none_too_many_and_no_time_are_told_apart() {
        let mut register = register();
        register.push(resource(
            "sala2",
            "Sala de treinamento",
            1,
            ResourceStatus::Active,
        ));
        let several = check_reservation(
            &proposal("uma sala", 1, Some("2031-02-11T14:00"), None),
            &register,
            &[],
            NOW,
        );
        assert_eq!(
            several.availability,
            Availability::Several(vec![
                "Sala de reuniões do 2º andar".into(),
                "Sala de treinamento".into()
            ])
        );
        assert_eq!(several.resource_uid, None, "the person chooses");
        let none = check_reservation(
            &proposal("2 (dois) veículos", 2, Some("2031-02-11T14:00"), None),
            &register,
            &[],
            NOW,
        );
        assert_eq!(none.availability, Availability::NoMatch);
        assert_eq!(none.resource_uid, None);
        let too_many = check_reservation(
            &proposal("20 cadeiras", 60, Some("2031-02-11T14:00"), None),
            &register,
            &[],
            NOW,
        );
        assert_eq!(
            too_many.availability,
            Availability::TooMany {
                resource: "Cadeiras empilháveis".into(),
                has: 40
            }
        );
        let no_time = check_reservation(&proposal("auditório", 1, None, None), &register, &[], NOW);
        assert_eq!(
            no_time.availability,
            Availability::NoTime {
                resource: "Auditório".into()
            }
        );
        assert_eq!(no_time.resource_uid.as_deref(), Some("aud"));
    }

    #[test]
    fn quantity_counts_against_what_others_hold() {
        let register = register();
        let mut taking = held("u1", "cad", "2031-02-11T08:00", "2031-02-11T18:00");
        taking.quantity = 30;
        let answer = check_reservation(
            &proposal(
                "20 cadeiras",
                20,
                Some("2031-02-11T09:00"),
                Some("2031-02-11T12:00"),
            ),
            &register,
            &[taking],
            NOW,
        );
        assert!(matches!(answer.availability, Availability::Busy { .. }));
    }

    #[test]
    fn the_draft_carries_the_proposal_and_invents_nothing_but_a_flagged_end() {
        let given = proposal(
            "auditório",
            1,
            Some("2031-02-11T14:00"),
            Some("2031-02-11T17:00"),
        );
        let (draft, check) = use_draft_from_proposal(&given, 7, Some("aud"), "Servidor A", NOW);
        assert_eq!(check, TimeCheck::Given);
        assert_eq!(draft.resource_uid, "aud");
        assert_eq!(draft.quantity, 1);
        assert_eq!(draft.who, "Servidor A");
        assert_eq!(draft.purpose, "Reunião de preparação");
        assert_eq!(draft.start, "2031-02-11T14:00");
        assert_eq!(draft.end, "2031-02-11T17:00");
        assert_eq!(draft.document_id, Some(7));
        assert_eq!(draft.proposal_id, "res1");
        assert!(draft.uid.is_empty(), "never saved by the builder");
        assert_eq!(draft.status, UseStatus::Reserved);
        assert!(draft.saiop_id.is_none() && draft.task_id.is_none());

        let open_end = proposal("20 cadeiras", 20, Some("2031-02-11T23:30"), None);
        let (draft, check) = use_draft_from_proposal(&open_end, 7, None, "", NOW);
        assert_eq!(check, TimeCheck::EndAssumed);
        assert_eq!(draft.start, "2031-02-11T23:30");
        assert_eq!(draft.end, "2031-02-12T00:30");
        assert_eq!(draft.quantity, 20);
        assert_eq!(draft.resource_uid, "", "several or none: nothing chosen");

        let no_time = proposal("auditório", 1, None, None);
        let (draft, check) = use_draft_from_proposal(&no_time, 7, None, "", NOW);
        assert_eq!(check, TimeCheck::Assumed);
        assert!(parse_moment(&draft.start).is_ok() && parse_moment(&draft.end).is_ok());
    }

    #[test]
    fn a_prefilled_use_is_unsaved_work_and_a_named_resource_too() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        let mut panel = ResourcesPanel::default();
        let given = proposal(
            "auditório",
            1,
            Some("2031-02-11T14:00"),
            Some("2031-02-11T17:00"),
        );
        let (draft, check) = use_draft_from_proposal(&given, 7, None, "Servidor A", NOW);
        assert!(!panel.dirty());
        panel
            .new_use_prefilled(&store, draft.clone(), check)
            .unwrap();
        assert!(panel.dirty(), "leaving must ask");
        assert!(panel.time_check.is_none(), "times came from the document");
        // Another one is refused while this one is open and unsaved.
        assert!(panel.new_use_prefilled(&store, draft, check).is_err());
        assert!(panel.new_resource_named("veículos").is_err());
        let mut other = ResourcesPanel::default();
        other.new_resource_named("2 (dois) veículos").unwrap();
        assert_eq!(
            other.res_editor.as_ref().map(|r| r.name.as_str()),
            Some("2 (dois) veículos")
        );
        assert!(other.dirty());
        let flagged = proposal("auditório", 1, Some("2031-02-11T14:00"), None);
        let (draft, check) = use_draft_from_proposal(&flagged, 7, None, "", NOW);
        let mut third = ResourcesPanel::default();
        third.new_use_prefilled(&store, draft, check).unwrap();
        assert!(third.time_check.is_some(), "the end is flagged");
    }
}

/// Review 4 of the fixes of the real test (0.52.0): "Criar tarefa de
/// devolução" and the deletes of the fichas compare the record saved now
/// with what the ficha read, as "Salvar" does. Red at c1320d3.
#[cfg(test)]
mod rev5_tests {
    use super::*;

    fn seeded_store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("acervo.sqlite3")).unwrap();
        crate::shots_data::seed(&mut store).unwrap();
        (dir, store)
    }

    fn panel_with_a_saved_use(store: &mut Store) -> (ResourcesPanel, Data) {
        let mut panel = ResourcesPanel::default();
        panel.new_use(store, None, None, None).unwrap();
        let room = store
            .list_resources()
            .unwrap()
            .into_iter()
            .find(|r| r.name == "Auditório")
            .unwrap();
        {
            let editor = panel.use_editor.as_mut().unwrap();
            editor.resource_uid = room.uid.clone();
            editor.who = "Servidor C".into();
            editor.start = "2031-02-10T09:00".into();
            editor.end = "2031-02-10T11:00".into();
        }
        panel.form.start_date = "2031-02-10".into();
        let now = now_moment();
        assert!(panel.save_use_as(store, &now, None), "{}", panel.use_error);
        let data = Data {
            now,
            today: chrono::Local::now().date_naive(),
            resources: store.list_resources().unwrap(),
            uses: store.list_resource_uses().unwrap(),
        };
        (panel, data)
    }

    fn set_version(store: &Store, kind: &str, uid: &str, version: i64) {
        store
            .conn
            .execute(
                "UPDATE item_versions SET version=?1 WHERE kind=?2 AND item_id=?3",
                rusqlite::params![version, kind, crate::work_templates::version_key(uid)],
            )
            .unwrap();
    }

    fn stored_use(store: &Store, uid: &str) -> Option<ResourceUse> {
        store
            .list_resource_uses()
            .unwrap()
            .into_iter()
            .find(|u| u.uid == uid)
    }

    /// The use saved elsewhere with another sector, on the number the
    /// ficha holds.
    fn use_changed_there(store: &mut Store, panel: &ResourcesPanel) -> String {
        let held = panel.use_version.unwrap();
        let mut there = panel.use_saved.clone().unwrap();
        there.sector = "Setor de lá".into();
        store.save_resource_use(&there, Some(held)).unwrap();
        set_version(store, "resource_use", &there.uid, held);
        there.uid
    }

    /// Finding 2: "Criar tarefa de devolução" on a clean ficha wrote the
    /// use as the ficha read it over the one changed elsewhere.
    #[test]
    fn rev5_the_return_task_never_writes_over_a_use_changed_elsewhere() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let tasks_before = store.list_tasks().unwrap().len();
        let uid = use_changed_there(&mut store, &panel);
        panel.create_return_task(&mut store, &data);
        let now = stored_use(&store, &uid).unwrap();
        assert_eq!(now.sector, "Setor de lá", "nothing written over it");
        assert_eq!(now.task_id, None);
        assert!(panel.use_error.contains("Conflito"), "{}", panel.use_error);
        assert_eq!(
            store.list_tasks().unwrap().len(),
            tasks_before,
            "no task left behind"
        );
        // "Descartar" shows the use as saved now; the button then works.
        panel.run_use_action(
            &mut store,
            &data,
            panel.use_editor.clone().unwrap(),
            UseAction::Revert,
        );
        panel.create_return_task(&mut store, &data);
        let now = stored_use(&store, &uid).unwrap();
        assert_eq!(now.sector, "Setor de lá");
        assert!(now.task_id.is_some(), "{}", panel.use_error);
    }

    /// Only the version moved: the return task is made at once.
    #[test]
    fn rev5_the_return_task_when_only_the_version_moved() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let same = panel.use_saved.clone().unwrap();
        store.save_resource_use(&same, panel.use_version).unwrap();
        panel.create_return_task(&mut store, &data);
        assert!(panel.use_error.is_empty(), "{}", panel.use_error);
        assert!(stored_use(&store, &same.uid).unwrap().task_id.is_some());
    }

    /// Finding 3: deleting a use changed elsewhere on the same number is
    /// refused with a sentence that says so; only the version moved, the
    /// delete goes through.
    #[test]
    fn rev5_deleting_a_use_changed_elsewhere_is_refused() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let uid = use_changed_there(&mut store, &panel);
        let ed = panel.use_editor.clone().unwrap();
        panel.run_use_action(&mut store, &data, ed, UseAction::Delete);
        assert!(stored_use(&store, &uid).is_some(), "not deleted");
        assert!(
            panel.use_error.contains("Nada foi apagado"),
            "{}",
            panel.use_error
        );

        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let same = panel.use_saved.clone().unwrap();
        store.save_resource_use(&same, panel.use_version).unwrap();
        let ed = panel.use_editor.clone().unwrap();
        panel.run_use_action(&mut store, &data, ed, UseAction::Delete);
        assert!(panel.use_error.is_empty(), "{}", panel.use_error);
        assert!(stored_use(&store, &same.uid).is_none(), "deleted");
    }

    /// The same for a resource.
    #[test]
    fn rev5_deleting_a_resource_changed_elsewhere_is_refused() {
        let (_dir, mut store) = seeded_store();
        let uid = store
            .save_resource(
                &Resource {
                    name: "Projetor".into(),
                    ..Default::default()
                },
                None,
            )
            .unwrap();
        let read = |store: &Store| {
            store
                .list_resources()
                .unwrap()
                .into_iter()
                .find(|r| r.uid == uid)
        };
        let mut panel = ResourcesPanel::default();
        panel.load_resource(&store, read(&store).unwrap());
        let held = panel.res_version.unwrap();
        let mut there = read(&store).unwrap();
        there.location = "Bloco de lá".into();
        store.save_resource(&there, Some(held)).unwrap();
        set_version(&store, "resource", &uid, held);
        let ed = panel.res_editor.clone().unwrap();
        panel.delete_resource_now(&mut store, &ed);
        assert!(read(&store).is_some(), "not deleted");
        assert!(
            panel.res_error.contains("Nada foi apagado"),
            "{}",
            panel.res_error
        );

        // Only the version moved.
        panel.load_resource(&store, read(&store).unwrap());
        let same = read(&store).unwrap();
        store.save_resource(&same, panel.res_version).unwrap();
        let ed = panel.res_editor.clone().unwrap();
        panel.delete_resource_now(&mut store, &ed);
        assert!(panel.res_error.is_empty(), "{}", panel.res_error);
        assert!(read(&store).is_none(), "deleted");
    }

    /// F6d (§6.1): a use goes to the Lixeira: the button, the question and
    /// the notice say so.
    #[test]
    fn f6d_a_use_moves_to_the_lixeira() {
        let (_dir, mut store) = seeded_store();
        let (mut panel, data) = panel_with_a_saved_use(&mut store);
        let ed = panel.use_editor.clone().unwrap();
        let mut action = None;
        let text = crate::widgets::painted(|ui| panel.use_footer(ui, &ed, false, &mut action));
        assert!(text.contains("Mover para a Lixeira…"), "{text}");
        assert!(!text.contains("Apagar de vez"), "{text}");
        panel.confirm_delete_use = true;
        let text = crate::widgets::painted(|ui| panel.use_footer(ui, &ed, false, &mut action));
        assert!(
            text.contains(
                "Mover este uso para a Lixeira? O horário fica livre para outras reservas."
            ),
            "{text}"
        );
        assert!(
            text.contains(
                "Mover para a Lixeira
"
            ),
            "{text}"
        );
        panel.run_use_action(&mut store, &data, ed, UseAction::Delete);
        assert_eq!(
            panel.message,
            "Uso movido para a Lixeira. Para restaurar, use Ajustes ▸ Lixeira."
        );
    }
}
