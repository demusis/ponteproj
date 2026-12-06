//! Search across the whole library — documents, tasks, projects,
//! atendimentos, resources and uses of resources — in one box (Ctrl+K), over whatever
//! area is on screen.
use super::{Leave, PonteApp};
use crate::resources::{Resource, ResourceStatus, ResourceUse, UseStatus};
use crate::saiop::SaiopAttendance;
use crate::tasks::Task;
use crate::theme::{self, S1, S2, S3};
use crate::widgets::{self, Tone};
use chrono::Datelike;
use eframe::egui::{self, RichText};
use std::time::{Duration, Instant};

/// Rows shown per group; the rest is summed up in an "e mais N" line.
const GROUP_LIMIT: usize = 8;
/// Fewer characters than this do not search.
const MIN_CHARS: usize = 2;
/// Pause after the last keystroke before searching.
const DEBOUNCE: Duration = Duration::from_millis(200);
const PANEL_WIDTH: f32 = 640.0;

/// A document found.
struct DocumentRow {
    id: i64,
    number: String,
    title: String,
    /// "Manual" or "E-mail" for what was made in the Ponte.
    kind: Option<&'static str>,
    /// Uids of the document's categories.
    categories: Vec<String>,
}

/// A task found.
struct TaskRow {
    id: i64,
    title: String,
    /// "number · title" of the task's document, when known.
    document: String,
    /// The task belongs to no document: "Sem documento" is shown instead.
    standalone: bool,
    due_date: String,
    done: bool,
    /// Uids of the task's categories.
    categories: Vec<String>,
}

/// A project found.
struct ProjectRow {
    uid: String,
    name: String,
    /// The objective, as one muted line.
    objective: String,
    status: crate::projects::ProjectStatus,
}

/// An atendimento found.
struct AttendanceRow {
    id: i64,
    reference: String,
    subject: String,
    status: String,
}

/// A resource found.
struct ResourceRow {
    uid: String,
    name: String,
    /// "Sala · 2º andar": the kind and where it is, as one muted line.
    detail: String,
    active: bool,
}

/// A use of a resource found.
struct ResourceUseRow {
    uid: String,
    /// The line from `use_line`.
    text: String,
    tone: Tone,
    /// The situation as the person reads it.
    label: String,
}

/// At most `GROUP_LIMIT` rows of a group and how many were left out.
struct Group<T> {
    rows: Vec<T>,
    more: usize,
}

impl<T> Default for Group<T> {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            more: 0,
        }
    }
}

impl<T> Group<T> {
    fn limited(mut all: Vec<T>) -> Self {
        let more = all.len().saturating_sub(GROUP_LIMIT);
        all.truncate(GROUP_LIMIT);
        Self { rows: all, more }
    }
}

#[derive(Default)]
struct Results {
    commands: Vec<Command>,
    documents: Group<DocumentRow>,
    tasks: Group<TaskRow>,
    projects: Group<ProjectRow>,
    attendances: Group<AttendanceRow>,
    resources: Group<ResourceRow>,
    resource_uses: Group<ResourceUseRow>,
    /// Numbers of records deleted for good (nothing to open).
    purged: Group<String>,
    /// Every category, to draw the chips of the rows.
    categories: Vec<crate::categories::Category>,
    /// Why the library could not be read, if it could not.
    error: Option<String>,
    /// The task the text after `>` describes ("> revisar parecer 15/12").
    capture: Option<Capture>,
    /// The capture row comes before the actions (no action matches the text).
    capture_first: bool,
}

impl Results {
    fn total(&self) -> usize {
        self.documents.rows.len()
            + self.tasks.rows.len()
            + self.projects.rows.len()
            + self.attendances.rows.len()
            + self.resources.rows.len()
            + self.resource_uses.rows.len()
            + self.commands.len()
            + usize::from(self.capture.is_some())
    }
}

/// What the person chose.
enum Pick {
    Command(Command),
    /// A task typed in one line: the form opens filled in.
    Capture(Capture),
    Document(i64),
    Task(i64),
    /// A project, by uid.
    Project(String),
    Attendance(i64),
    /// A resource, by uid.
    Resource(String),
    /// A use of a resource, by uid.
    ResourceUse(String),
}

/// An action the box offers besides records ("Ações"). Each one goes through
/// `PonteApp::navigate`, so unsaved edits are protected as for any other move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Command {
    NewTask,
    NewProject,
    NewManual,
    NewAttendance,
    NewReservation,
    Today,
    Week,
    Documents,
    Tasks,
    Projects,
    Attendances,
    Resources,
    Templates,
    Settings,
    Help,
}

impl Command {
    const ALL: [Command; 15] = [
        Self::NewTask,
        Self::NewProject,
        Self::NewManual,
        Self::NewAttendance,
        Self::NewReservation,
        Self::Today,
        Self::Week,
        Self::Documents,
        Self::Tasks,
        Self::Projects,
        Self::Attendances,
        Self::Resources,
        Self::Templates,
        Self::Settings,
        Self::Help,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::NewTask => "Nova tarefa",
            Self::NewProject => "Novo projeto",
            Self::NewManual => "Novo registro manual",
            Self::NewAttendance => "Nova entrada em Atendimentos",
            Self::NewReservation => "Nova reserva",
            Self::Today => "Abrir Hoje e pendências",
            Self::Week => "Planejar a semana",
            Self::Documents => "Abrir documentos",
            Self::Tasks => "Abrir tarefas",
            Self::Projects => "Abrir projetos",
            Self::Attendances => "Abrir atendimentos",
            Self::Resources => "Abrir reservas e recursos",
            Self::Templates => "Abrir modelos",
            Self::Settings => "Abrir ajustes e sincronização",
            Self::Help => "Abrir a ajuda (guia do usuário)",
        }
    }

    /// The keyboard shortcut that does the same, when there is one.
    fn shortcut(self) -> &'static str {
        match self {
            Self::Today => "Ctrl+1",
            Self::Documents => "Ctrl+2",
            Self::Tasks => "Ctrl+3",
            Self::Attendances => "Ctrl+4",
            Self::Templates => "Ctrl+5",
            Self::Resources => "Ctrl+6",
            Self::Projects => "Ctrl+7",
            _ => "",
        }
    }
}

/// The actions that match the text: empty or starting with `>` lists them,
/// the rest of the text filters by name, ignoring case and accents.
fn commands(query: &str) -> Vec<Command> {
    let needle = fold(query.trim().trim_start_matches('>').trim());
    Command::ALL
        .into_iter()
        .filter(|command| fields_match(&needle, &[command.label()]))
        .collect()
}

/// A task typed in one line after `>`: the title and, when the line ends in
/// a recognised date, the deadline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Capture {
    pub title: String,
    pub due: Option<chrono::NaiveDate>,
    /// A time written after the date. The task has a deadline date but no
    /// deadline time, so it is only kept as text in the title (`form_title`).
    pub time: Option<chrono::NaiveTime>,
}

impl Capture {
    /// The title the form is filled with: the time, which the task cannot
    /// hold as data, stays at the end of the title ("ligar amanhã 14:00"
    /// gives "ligar 14:00").
    fn form_title(&self) -> String {
        match self.time {
            Some(time) => format!("{} {}", self.title, time.format("%H:%M")),
            None => self.title.clone(),
        }
    }

    /// The deadline as stored (`AAAA-MM-DD`), empty when there is none.
    fn due_iso(&self) -> String {
        self.due
            .map(|date| date.format("%Y-%m-%d").to_string())
            .unwrap_or_default()
    }

    /// The row's text: exactly what the form will be filled with.
    fn row_text(&self) -> String {
        let due = match self.due {
            Some(date) => format!("prazo {}", date.format("%d/%m/%Y")),
            None => "sem prazo".to_owned(),
        };
        format!("Nova tarefa: \"{}\" · {due}", self.form_title())
    }
}

/// The next `weekday` strictly after `today` (a week ahead when it is that
/// very weekday).
fn next_weekday(today: chrono::NaiveDate, weekday: chrono::Weekday) -> chrono::NaiveDate {
    let from = i64::from(today.weekday().num_days_from_monday());
    let to = i64::from(weekday.num_days_from_monday());
    today + chrono::Duration::days((to - from + 6).rem_euclid(7) + 1)
}

/// A date the end of a capture line may hold: `hoje`, `amanhã`, a weekday
/// (`segunda`…`domingo`, with or without `-feira`) or a typed date.
fn capture_date(token: &str, today: chrono::NaiveDate) -> Option<chrono::NaiveDate> {
    let word = fold(token);
    let word = word.strip_suffix("-feira").unwrap_or(&word);
    let weekday = match word {
        "hoje" => return Some(today),
        "amanha" => return Some(today + chrono::Duration::days(1)),
        "segunda" => chrono::Weekday::Mon,
        "terca" => chrono::Weekday::Tue,
        "quarta" => chrono::Weekday::Wed,
        "quinta" => chrono::Weekday::Thu,
        "sexta" => chrono::Weekday::Fri,
        "sabado" => chrono::Weekday::Sat,
        "domingo" => chrono::Weekday::Sun,
        _ => {
            if !word.starts_with(|c: char| c.is_ascii_digit()) {
                return None;
            }
            let iso = crate::labels::parse_typed_date_on(token, today)?;
            return chrono::NaiveDate::parse_from_str(&iso, "%Y-%m-%d").ok();
        }
    };
    Some(next_weekday(today, weekday))
}

/// `14:00`, `14h`, `14h30`; a bare number is not a time here.
fn capture_time(token: &str) -> Option<chrono::NaiveTime> {
    let token = token.to_lowercase();
    if !token.starts_with(|c: char| c.is_ascii_digit()) || !token.contains([':', 'h']) {
        return None;
    }
    let iso = crate::labels::parse_typed_time(&token)?;
    chrono::NaiveTime::parse_from_str(&iso, "%H:%M").ok()
}

/// Reads the line typed after `>`. A date is recognised only at the end of
/// the line (`hoje`, `amanhã`, a weekday, or `dd/mm`, `dd/mm/aaaa`…),
/// optionally followed by a time (`14:00`, `14h`, `14h30`, with an optional
/// `às` before it); everything before is the title. A date word inside the
/// title stays title text. The title is empty when the line has nothing else.
pub(super) fn parse_capture(text: &str, today: chrono::NaiveDate) -> Capture {
    let mut tokens: Vec<&str> = text.split_whitespace().collect();
    let mut time = None;
    let mut due = None;
    // The date is the last token, or the one before a final time.
    if let Some(found) = tokens.last().and_then(|t| capture_date(t, today)) {
        due = Some(found);
        tokens.pop();
    } else if tokens.len() >= 2 {
        if let Some(clock) = tokens.last().and_then(|t| capture_time(t)) {
            let mut before = tokens.len() - 1;
            if before >= 2 && fold(tokens[before - 1]) == "as" {
                before -= 1;
            }
            if let Some(found) = capture_date(tokens[before - 1], today) {
                due = Some(found);
                time = Some(clock);
                tokens.truncate(before - 1);
            }
        }
    }
    Capture {
        title: tokens.join(" "),
        due,
        time,
    }
}

/// The capture the text asks for: it starts with `>` and has a title.
fn capture_for(text: &str, today: chrono::NaiveDate) -> Option<Capture> {
    let rest = text.trim().strip_prefix('>')?;
    let capture = parse_capture(rest, today);
    (!capture.title.is_empty()).then_some(capture)
}

/// What the search box holds between frames.
#[derive(Default)]
pub(super) struct GlobalSearch {
    /// The box is on screen.
    pub open: bool,
    query: String,
    /// The text the shown results were searched for.
    searched: String,
    /// When the text last changed and has not been searched yet.
    edited_at: Option<Instant>,
    results: Results,
    highlight: Option<usize>,
    /// Put the keyboard in the field (set when the box opens).
    focus_field: bool,
    was_open: bool,
    /// Search at once, without waiting (the pictures of the tour).
    immediate: bool,
}

#[cfg(feature = "shots")]
impl GlobalSearch {
    /// Opens the box with this text already searched, for the tour.
    // Used by the tour steps, which are not in this file.
    pub(super) fn shots_open(&mut self, query: &str) {
        self.query = query.to_owned();
        self.open = true;
        self.immediate = true;
        self.focus_field = false;
    }
}

/// Lowercase without accents, for comparing text.
fn fold(value: &str) -> String {
    crate::labels::fold(value)
}

/// Every word of the (already folded) `needle` appears in some of the fields.
fn fields_match(needle: &str, fields: &[&str]) -> bool {
    let haystack = fold(&fields.join("\n"));
    needle
        .split_whitespace()
        .all(|word| haystack.contains(word))
}

fn task_matches(task: &Task, needle: &str) -> bool {
    fields_match(needle, &[&task.title, &task.notes, &task.assignee])
}

/// Name and objective.
fn project_matches(project: &crate::projects::Project, needle: &str) -> bool {
    fields_match(needle, &[&project.name, &project.objective])
}

fn attendance_matches(attendance: &SaiopAttendance, needle: &str) -> bool {
    fields_match(
        needle,
        &[
            &attendance.reference_raw,
            &attendance.subject,
            &attendance.observation,
            &attendance.assignee,
        ],
    )
}

/// Name, where it is and identification (patrimônio, ISBN…).
fn resource_matches(resource: &Resource, needle: &str) -> bool {
    fields_match(
        needle,
        &[&resource.name, &resource.location, &resource.identification],
    )
}

/// Resource name, who, sector and purpose; never the notes.
fn resource_use_matches(item: &ResourceUse, resource_name: &str, needle: &str) -> bool {
    fields_match(
        needle,
        &[resource_name, &item.who, &item.sector, &item.purpose],
    )
}

/// Closed uses (returned, cancelled) older than this many days stay out of
/// the search: they are history, and leaving them out keeps the search fast
/// and the results about what is current. The Recursos area still lists them.
const CLOSED_USE_DAYS: i64 = 90;

/// The moment before which a closed use is left out of the search.
fn closed_use_cutoff(now: &str) -> String {
    crate::resources::parse_moment(now)
        .map(|moment| {
            crate::resources::format_moment(moment - chrono::Duration::days(CLOSED_USE_DAYS))
        })
        .unwrap_or_default()
}

/// Open uses always count; closed ones only when they ended after `cutoff`.
fn use_is_searchable(item: &ResourceUse, cutoff: &str) -> bool {
    match item.status {
        UseStatus::Reserved | UseStatus::InUse => true,
        UseStatus::Returned | UseStatus::Cancelled => item.end.as_str() >= cutoff,
    }
}

/// The uses that match, open ones first, then closed ones, the latest first.
fn matching_uses<'a>(
    uses: &'a [ResourceUse],
    resources: &[Resource],
    needle: &str,
    now: &str,
) -> Vec<(&'a ResourceUse, String)> {
    let cutoff = closed_use_cutoff(now);
    let name_of = |uid: &str| {
        resources
            .iter()
            .find(|r| r.uid == uid)
            .map_or("Recurso removido", |r| r.name.as_str())
            .to_owned()
    };
    let (mut open, mut closed): (Vec<_>, Vec<_>) = uses
        .iter()
        .filter(|item| use_is_searchable(item, &cutoff))
        .filter_map(|item| {
            let name = name_of(&item.resource_uid);
            resource_use_matches(item, &name, needle).then_some((item, name))
        })
        .partition(|(item, _)| matches!(item.status, UseStatus::Reserved | UseStatus::InUse));
    open.sort_by(|a, b| a.0.start.cmp(&b.0.start));
    closed.sort_by(|a, b| b.0.start.cmp(&a.0.start));
    open.extend(closed);
    open
}

/// The projects that match, the ones still going first (each part keeps its order).
fn matching_projects(list: Vec<crate::projects::Project>, needle: &str) -> Vec<ProjectRow> {
    use crate::projects::ProjectStatus;
    let (live, closed): (Vec<_>, Vec<_>) = list
        .into_iter()
        .filter(|p| project_matches(p, needle))
        .partition(|p| {
            !matches!(
                p.status,
                ProjectStatus::Concluido | ProjectStatus::Arquivado
            )
        });
    live.into_iter()
        .chain(closed)
        .map(|p| ProjectRow {
            uid: p.uid,
            name: p.name,
            objective: p.objective,
            status: p.status,
        })
        .collect()
}

fn task_done(task: &Task) -> bool {
    task.completed_at.is_some() || task.status == "concluida"
}

/// The tasks that match, open ones first (each part keeps its order).
fn matching_tasks(tasks: Vec<Task>, needle: &str) -> Vec<Task> {
    let (done, open): (Vec<Task>, Vec<Task>) = tasks
        .into_iter()
        .filter(|t| task_matches(t, needle))
        .partition(task_done);
    open.into_iter().chain(done).collect()
}

/// The next highlighted row when moving by `delta` over `total` rows,
/// wrapping at both ends.
fn move_highlight(current: Option<usize>, total: usize, delta: i32) -> Option<usize> {
    if total == 0 {
        return None;
    }
    let next = match current {
        None if delta >= 0 => 0,
        None => total - 1,
        Some(index) => (index as i64 + delta as i64).rem_euclid(total as i64) as usize,
    };
    Some(next)
}

/// "07/11" from "2026-11-07".
fn day_month(iso: &str) -> String {
    match (iso.get(8..10), iso.get(5..7)) {
        (Some(day), Some(month)) => format!("{day}/{month}"),
        _ => iso.to_owned(),
    }
}

/// Whether the text is an action or a capture line (empty or starting with `>`):
/// what [`GlobalSearch::run`] answers without touching the library.
fn is_command_text(text: &str) -> bool {
    let text = text.trim();
    text.is_empty() || text.starts_with('>')
}

/// A row made from the text itself (an action, the capture row) is only valid
/// while it was made from the text now in the field: a click on one that
/// belongs to an older text is ignored, so it never opens a task with the
/// previous title or deadline.
fn pick_is_current(pick: &Pick, query: &str, searched: &str) -> bool {
    !matches!(pick, Pick::Capture(_) | Pick::Command(_)) || query == searched
}

impl GlobalSearch {
    /// Runs the search for the text in the field.
    fn run(
        &mut self,
        store: &crate::storage::Store,
        index: &std::collections::BTreeMap<i64, (String, String)>,
    ) {
        self.edited_at = None;
        self.immediate = false;
        self.searched = self.query.clone();
        self.highlight = None;
        let text = self.query.trim().to_owned();
        if text.is_empty() || text.starts_with('>') {
            let commands = commands(&text);
            let capture = capture_for(&text, chrono::Local::now().date_naive());
            self.results = Results {
                // An action that matches the whole text ("> semana") keeps
                // coming first, so Enter still runs it.
                capture_first: commands.is_empty(),
                commands,
                capture,
                ..Results::default()
            };
            self.highlight = (self.results.total() > 0).then_some(0);
            return;
        }
        if text.chars().count() < MIN_CHARS {
            self.results = Results::default();
            return;
        }
        let needle = fold(&text);
        let mut results = Results {
            categories: store.list_categories_active().unwrap_or_default(),
            ..Results::default()
        };
        let mut errors = Vec::new();
        match store.purged_numbers(&text) {
            Ok(lines) => results.purged = Group::limited(lines),
            Err(error) => errors.push(error.to_string()),
        }
        match store.list_documents(&text) {
            Ok(documents) => {
                results.documents = Group::limited(
                    documents
                        .into_iter()
                        .map(|d| DocumentRow {
                            id: d.id,
                            number: d.document_number,
                            title: d.title,
                            categories: d.categories,
                            kind: if d.email {
                                Some("E-mail")
                            } else if d.whatsapp {
                                Some("WhatsApp")
                            } else if d.manual {
                                Some("Manual")
                            } else {
                                None
                            },
                        })
                        .collect(),
                );
            }
            Err(error) => errors.push(error.to_string()),
        }
        match store.list_tasks() {
            Ok(tasks) => {
                results.tasks = Group::limited(
                    matching_tasks(tasks, &needle)
                        .into_iter()
                        .map(|t| TaskRow {
                            id: t.id,
                            document: t
                                .document_id
                                .and_then(|id| index.get(&id))
                                .map(|(number, _)| number.clone())
                                .unwrap_or_default(),
                            standalone: t.document_id.is_none(),
                            done: task_done(&t),
                            due_date: t.due_date,
                            title: t.title,
                            categories: t.categories,
                        })
                        .collect(),
                );
            }
            Err(error) => errors.push(error.to_string()),
        }
        match store.list_projects_active() {
            Ok(list) => {
                results.projects = Group::limited(matching_projects(list, &needle));
            }
            Err(error) => errors.push(error.to_string()),
        }
        match store.list_saiop_attendances_active() {
            Ok(list) => {
                results.attendances = Group::limited(
                    list.into_iter()
                        .filter(|a| attendance_matches(a, &needle))
                        .map(|a| AttendanceRow {
                            id: a.id,
                            status: crate::saiop::status_label(&a.status).to_owned(),
                            reference: a.reference_raw,
                            subject: a.subject,
                        })
                        .collect(),
                );
            }
            Err(error) => errors.push(error.to_string()),
        }
        match (store.list_resources(), store.list_resource_uses()) {
            (Ok(resources), Ok(uses)) => {
                results.resources = Group::limited(
                    resources
                        .iter()
                        .filter(|r| resource_matches(r, &needle))
                        .map(|r| ResourceRow {
                            uid: r.uid.clone(),
                            name: r.name.clone(),
                            detail: r.location.trim().to_owned(),
                            active: r.status == ResourceStatus::Active,
                        })
                        .collect(),
                );
                let now = crate::resources::now_moment();
                results.resource_uses = Group::limited(
                    matching_uses(&uses, &resources, &needle, &now)
                        .into_iter()
                        .map(|(item, name)| {
                            let (text, tone, label) =
                                crate::resources_ui::use_line(&name, item, &now);
                            ResourceUseRow {
                                uid: item.uid.clone(),
                                text,
                                tone,
                                label,
                            }
                        })
                        .collect(),
                );
            }
            (Err(error), _) | (_, Err(error)) => errors.push(error.to_string()),
        }
        if !errors.is_empty() {
            results.error = Some(errors.join("; "));
        }
        self.highlight = if results.total() > 0 { Some(0) } else { None };
        self.results = results;
    }

    /// The row at this position counting across the groups.
    fn pick_at(&self, index: usize) -> Option<Pick> {
        let r = &self.results;
        let documents = r.documents.rows.len();
        let tasks = r.tasks.rows.len();
        let projects = r.projects.rows.len();
        let attendances = r.attendances.rows.len();
        let resources = r.resources.rows.len();
        let records =
            documents + tasks + projects + attendances + resources + r.resource_uses.rows.len();
        if index >= records {
            let mut rest = index - records;
            let capture = r.capture.clone().map(Pick::Capture);
            if r.capture_first {
                if rest == 0 {
                    return capture;
                }
                rest -= 1;
            } else if rest == r.commands.len() {
                return capture;
            }
            return r.commands.get(rest).copied().map(Pick::Command);
        }
        if index < documents {
            Some(Pick::Document(r.documents.rows[index].id))
        } else if index < documents + tasks {
            Some(Pick::Task(r.tasks.rows[index - documents].id))
        } else if index < documents + tasks + projects {
            Some(Pick::Project(
                r.projects.rows[index - documents - tasks].uid.clone(),
            ))
        } else if index < documents + tasks + projects + attendances {
            Some(Pick::Attendance(
                r.attendances.rows[index - documents - tasks - projects].id,
            ))
        } else if index < documents + tasks + projects + attendances + resources {
            Some(Pick::Resource(
                r.resources.rows[index - documents - tasks - projects - attendances]
                    .uid
                    .clone(),
            ))
        } else {
            r.resource_uses
                .rows
                .get(index - documents - tasks - projects - attendances - resources)
                .map(|u| Pick::ResourceUse(u.uid.clone()))
        }
    }
}

/// One row; returns whether it was clicked.
fn result_row(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    highlighted: bool,
    scroll: bool,
    muted: bool,
    add: impl FnOnce(&mut egui::Ui),
) -> bool {
    let p = theme::c();
    let response = ui
        .scope_builder(
            egui::UiBuilder::new()
                .id_salt(id)
                .sense(egui::Sense::click()),
            |ui| {
                let hovered = ui.response().hovered();
                egui::Frame::new()
                    .fill(if highlighted || hovered {
                        p.primary_soft
                    } else {
                        egui::Color32::TRANSPARENT
                    })
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                    .inner_margin(egui::Margin::symmetric(S2 as i8, 7))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        if muted {
                            ui.multiply_opacity(0.6);
                        }
                        add(ui);
                    });
            },
        )
        .response
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if highlighted && scroll {
        response.scroll_to_me(None);
    }
    response.clicked()
}

fn purged_lines(ui: &mut egui::Ui, lines: &Group<String>) {
    for line in &lines.rows {
        widgets::small_muted(ui, line);
    }
    more_line(ui, lines.more);
}

fn more_line(ui: &mut egui::Ui, more: usize) {
    if more > 0 {
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            ui.add_space(S2);
            widgets::small_muted(ui, format!("e mais {more}"));
        });
    }
}

impl PonteApp {
    /// Draws the search box when it is open. Called on every frame.
    pub(super) fn global_search(&mut self, ctx: &egui::Context) {
        if !self.global_search.open {
            if self.global_search.was_open {
                // Closed: keep the text, forget the highlighted row.
                self.global_search.was_open = false;
                self.global_search.highlight = None;
            }
            return;
        }
        if !self.global_search.was_open {
            // The tour opens the box already searched and without focus; a
            // normal Ctrl+K focuses the field. Decide before forcing the
            // first (immediate) search that lists the actions.
            self.global_search.focus_field = !self.global_search.immediate;
            self.global_search.immediate = true;
            self.global_search.was_open = true;
            if self.global_search.highlight.is_none() && self.global_search.results.total() > 0 {
                self.global_search.highlight = Some(0);
            }
        }
        // The text may have changed: search after a short pause.
        let search = &mut self.global_search;
        if search.query != search.searched && search.edited_at.is_none() {
            search.edited_at = Some(Instant::now());
        }
        if search.query == search.searched {
            search.edited_at = None;
        }
        let due = match search.edited_at {
            Some(at) => at.elapsed() >= DEBOUNCE,
            None => false,
        };
        // The actions and the capture row ("> revisar 15/12") are a pure parse
        // of the text: they follow every keystroke at once, never a pause
        // behind it (a click in that pause would open the previous text).
        let parse_only = search.query != search.searched && is_command_text(&search.query);
        if search.immediate || due || parse_only {
            search.run(&self.store, &self.today.index);
        } else if let Some(at) = search.edited_at {
            ctx.request_repaint_after(DEBOUNCE.saturating_sub(at.elapsed()));
        }

        // Keys first, so the text field does not take them.
        let (up, down, enter, escape) = ctx.input_mut(|input| {
            use egui::{Key, Modifiers};
            (
                input.consume_key(Modifiers::NONE, Key::ArrowUp),
                input.consume_key(Modifiers::NONE, Key::ArrowDown),
                input.consume_key(Modifiers::NONE, Key::Enter),
                input.consume_key(Modifiers::NONE, Key::Escape),
            )
        });
        // Enter never opens a row of an older text: it searches first.
        let enter = if enter && self.global_search.query != self.global_search.searched {
            self.global_search.run(&self.store, &self.today.index);
            false
        } else {
            enter
        };
        let total = self.global_search.results.total();
        let mut moved = false;
        if up || down {
            let delta = if down { 1 } else { -1 };
            self.global_search.highlight =
                move_highlight(self.global_search.highlight, total, delta);
            moved = true;
        }
        let mut picked: Option<Pick> = None;
        if enter {
            if let Some(index) = self.global_search.highlight {
                picked = self.global_search.pick_at(index);
            }
        }
        let mut close = escape;

        // Dim backdrop: a click on it closes the box.
        let screen = ctx.content_rect();
        let backdrop = egui::Area::new(egui::Id::unique("global-search-backdrop"))
            .order(egui::Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, response) = ui.allocate_exact_size(screen.size(), egui::Sense::click());
                ui.painter()
                    .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(70));
                response
            });
        if backdrop.inner.clicked() {
            close = true;
        }

        let p = theme::c();
        let x = (screen.center().x - PANEL_WIDTH / 2.0).max(screen.left() + 8.0);
        let mut clicked: Option<Pick> = None;
        egui::Area::new(egui::Id::unique("global-search-panel"))
            .order(egui::Order::Tooltip)
            .fixed_pos(egui::pos2(x, screen.top() + 72.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(p.surface)
                    .stroke(egui::Stroke::new(1.0, p.outline))
                    .corner_radius(egui::CornerRadius::same(theme::RADIUS_CARD))
                    .shadow(egui::Shadow {
                        offset: [0, 6],
                        blur: 28,
                        spread: 0,
                        color: egui::Color32::from_black_alpha(60),
                    })
                    .inner_margin(egui::Margin::same(S3 as i8))
                    .show(ui, |ui| {
                        let inner = (PANEL_WIDTH.min(screen.width() - 16.0)) - 2.0 * S3;
                        ui.set_width(inner);
                        let search = &mut self.global_search;
                        let response = ui
                            .scope(|ui| {
                                ui.spacing_mut().text_edit_width = inner;
                                widgets::search(
                                    ui,
                                    &mut search.query,
                                    "Buscar no acervo ou > para ações",
                                    inner,
                                )
                            })
                            .inner;
                        if search.focus_field {
                            search.focus_field = false;
                            response.request_focus();
                            let len = search.query.chars().count();
                            let mut state =
                                egui::text_edit::TextEditState::load(ui.ctx(), response.id)
                                    .unwrap_or_default();
                            state
                                .cursor
                                .set_char_range(Some(egui::text::CCursorRange::two(
                                    egui::text::CCursor::new(0),
                                    egui::text::CCursor::new(len),
                                )));
                            state.store(ui.ctx(), response.id);
                        }
                        ui.add_space(S2);
                        let trimmed = search.query.trim();
                        if trimmed.is_empty() || trimmed == ">" {
                            widgets::small_muted(
                                ui,
                                "Digite > para criar uma tarefa: > revisar parecer 15/12",
                            );
                            ui.add_space(S1);
                        }
                        if trimmed.chars().count() < MIN_CHARS && !trimmed.is_empty() && !trimmed.starts_with('>') {
                            widgets::muted(
                                ui,
                                "Busque por número, assunto, texto, tarefa, atendimento ou recurso.",
                            );
                        } else if search.searched != search.query && search.results.total() == 0 {
                            // Still waiting for the pause: say nothing yet.
                        } else {
                            let query = search.searched.trim().to_owned();
                            clicked = draw_results(ui, search, &query, moved);
                        }
                    });
            });
        let search = &self.global_search;
        let clicked = clicked.filter(|pick| pick_is_current(pick, &search.query, &search.searched));
        let picked = picked.or(clicked);
        if let Some(pick) = picked {
            self.global_search.open = false;
            self.global_search.was_open = false;
            self.global_search.highlight = None;
            self.open_pick(pick, ctx);
        } else if close {
            self.global_search.open = false;
        }
    }

    /// Runs an action; every one of them moves through the same guards as
    /// the rail and the shortcuts.
    fn run_command(&mut self, command: Command, ctx: &egui::Context) {
        match command {
            Command::NewTask => self.navigate(Leave::NewTask(None)),
            Command::NewProject => self.navigate(Leave::NewProject),
            Command::Today => self.navigate(Leave::Today),
            Command::Week => self.navigate(Leave::Week(ctx.clone())),
            Command::NewManual => self.navigate(Leave::NewManual),
            Command::NewAttendance => self.navigate(Leave::NewAttendance),
            Command::NewReservation => self.navigate(Leave::NewReservation),
            Command::Documents => self.navigate(Leave::Documents),
            Command::Tasks => self.go_tasks(),
            Command::Projects => self.navigate(Leave::Projects),
            Command::Attendances => self.navigate(Leave::Saiop),
            Command::Resources => self.navigate(Leave::Resources),
            Command::Templates => self.navigate(Leave::Templates),
            Command::Settings => self.navigate(Leave::Settings),
            Command::Help => self.open_guide(),
        }
    }

    /// Goes to the chosen row through the app's own navigation.
    fn open_pick(&mut self, pick: Pick, ctx: &egui::Context) {
        match pick {
            Pick::Command(command) => self.run_command(command, ctx),
            Pick::Capture(capture) => self.navigate(Leave::NewTaskCaptured {
                title: capture.form_title(),
                due_date: capture.due_iso(),
            }),
            Pick::Document(id) => self.navigate(Leave::Select(id)),
            Pick::Task(id) => {
                let current = self
                    .store
                    .list_tasks()
                    .ok()
                    .and_then(|tasks| tasks.into_iter().find(|t| t.id == id));
                match current {
                    Some(task) => self.navigate(Leave::OpenTask(task)),
                    None => {
                        self.refresh();
                        self.message("Esta tarefa não está mais disponível.");
                    }
                }
            }
            Pick::Project(uid) => self.navigate(Leave::Project(uid)),
            Pick::Attendance(id) => {
                if self.saiop.focus_attendance(&self.store, id) {
                    self.navigate(Leave::Saiop);
                } else if self.saiop.dirty() {
                    self.error("Há um atendimento com alterações não salvas em Atendimentos. Salve ou descarte antes de abrir outro.");
                } else {
                    self.refresh();
                    self.message("Este atendimento não está mais disponível.");
                }
            }
            Pick::Resource(uid) => match self.resources.focus_resource(&self.store, &uid) {
                Ok(()) => self.navigate(Leave::Resources),
                Err(text) => self.error(text),
            },
            Pick::ResourceUse(uid) => self.open_use(&uid),
        }
    }
}

/// The row "Nova tarefa: "…" · prazo …"; returns whether it was clicked.
fn capture_row(
    ui: &mut egui::Ui,
    search: &GlobalSearch,
    capture: &Capture,
    index: usize,
    scroll: bool,
) -> bool {
    let p = theme::c();
    result_row(
        ui,
        "gs-capture",
        search.highlight == Some(index),
        scroll,
        false,
        |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = S2;
                ui.label(
                    RichText::new("›")
                        .font(theme::font_strong(theme::SIZE_BODY))
                        .color(p.primary),
                );
                ui.add(
                    egui::Label::new(capture.row_text())
                        .selectable(false)
                        .truncate(),
                );
            });
        },
    )
}

/// The groups of results in a scroll area; returns the row clicked, if any.
fn draw_results(
    ui: &mut egui::Ui,
    search: &GlobalSearch,
    query: &str,
    scroll_to_highlight: bool,
) -> Option<Pick> {
    let p = theme::c();
    let results = &search.results;
    if let Some(error) = &results.error {
        let (fg, bg) = Tone::Danger.colors();
        egui::Frame::new()
            .fill(bg)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.label(RichText::new(format!("Não foi possível buscar: {error}")).color(fg));
            });
        ui.add_space(S2);
    }
    if results.total() == 0 {
        if !results.purged.rows.is_empty() {
            purged_lines(ui, &results.purged);
        } else if results.error.is_none() {
            widgets::muted(ui, format!("Nada encontrado para \"{query}\"."));
            widgets::small_muted(ui, "Tente outra palavra ou só parte do número.");
        }
        return None;
    }
    let today = chrono::Local::now().date_naive().to_string();
    let mut clicked: Option<Pick> = None;
    let mut index = 0usize;
    egui::ScrollArea::vertical()
        .id_salt("global-search-results")
        .max_height(420.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut first = true;
            let mut heading = |ui: &mut egui::Ui, text: &str| {
                if !first {
                    ui.add_space(S2);
                }
                first = false;
                widgets::overline(ui, text, None);
                ui.add_space(S1);
            };
            if !results.documents.rows.is_empty() {
                heading(ui, "Documentos");
                for document in &results.documents.rows {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-doc", document.id),
                        on,
                        scroll_to_highlight,
                        false,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&document.number)
                                                .font(theme::font_strong(theme::SIZE_SMALL))
                                                .color(p.primary),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(RichText::new(&document.title))
                                            .selectable(false)
                                            .truncate(),
                                    );
                                });
                                if let Some(kind) = document.kind {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Min),
                                        |ui| {
                                            widgets::pill(ui, kind, Tone::Neutral);
                                            crate::category_ui::category_chips_compact(
                                                ui,
                                                &document.categories,
                                                &results.categories,
                                                2,
                                            );
                                        },
                                    );
                                } else if !document.categories.is_empty() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Min),
                                        |ui| {
                                            crate::category_ui::category_chips_compact(
                                                ui,
                                                &document.categories,
                                                &results.categories,
                                                2,
                                            );
                                        },
                                    );
                                }
                            });
                        },
                    ) {
                        clicked = Some(Pick::Document(document.id));
                    }
                    index += 1;
                }
                more_line(ui, results.documents.more);
            }
            if !results.tasks.rows.is_empty() {
                heading(ui, "Tarefas");
                for task in &results.tasks.rows {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-task", task.id),
                        on,
                        scroll_to_highlight,
                        task.done,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&task.title)
                                                .font(theme::font_strong(theme::SIZE_BODY)),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                    if !task.document.is_empty() || task.standalone {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(if task.standalone {
                                                    "Sem documento"
                                                } else {
                                                    task.document.as_str()
                                                })
                                                .size(theme::SIZE_SMALL)
                                                .color(p.muted),
                                            )
                                            .selectable(false)
                                            .truncate(),
                                        );
                                    }
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        let (text, tone) = if task.done {
                                            ("Concluída".to_owned(), Tone::Ok)
                                        } else if task.due_date.is_empty() {
                                            ("Sem prazo".to_owned(), Tone::Neutral)
                                        } else if task.due_date.as_str() < today.as_str() {
                                            (
                                                format!("Atrasada · {}", day_month(&task.due_date)),
                                                Tone::Danger,
                                            )
                                        } else if task.due_date == today {
                                            ("Hoje".to_owned(), Tone::Warn)
                                        } else {
                                            (day_month(&task.due_date), Tone::Info)
                                        };
                                        widgets::pill(ui, text, tone);
                                        crate::category_ui::category_chips_compact(
                                            ui,
                                            &task.categories,
                                            &results.categories,
                                            2,
                                        );
                                    },
                                );
                            });
                        },
                    ) {
                        clicked = Some(Pick::Task(task.id));
                    }
                    index += 1;
                }
                more_line(ui, results.tasks.more);
            }
            if !results.projects.rows.is_empty() {
                heading(ui, "Projetos");
                for project in &results.projects.rows {
                    let on = search.highlight == Some(index);
                    let closed = matches!(
                        project.status,
                        crate::projects::ProjectStatus::Concluido
                            | crate::projects::ProjectStatus::Arquivado
                    );
                    if result_row(
                        ui,
                        ("gs-project", &project.uid),
                        on,
                        scroll_to_highlight,
                        closed,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        widgets::pill(ui, project.status.label(), Tone::Neutral);
                                        ui.with_layout(
                                            egui::Layout::top_down(egui::Align::Min),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.y = 2.0;
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&project.name).font(
                                                            theme::font_strong(theme::SIZE_BODY),
                                                        ),
                                                    )
                                                    .selectable(false)
                                                    .truncate(),
                                                );
                                                if !project.objective.is_empty() {
                                                    ui.add(
                                                        egui::Label::new(
                                                            RichText::new(
                                                                project
                                                                    .objective
                                                                    .lines()
                                                                    .next()
                                                                    .unwrap_or_default(),
                                                            )
                                                            .size(theme::SIZE_SMALL)
                                                            .color(p.muted),
                                                        )
                                                        .selectable(false)
                                                        .truncate(),
                                                    );
                                                }
                                            },
                                        );
                                    },
                                );
                            });
                        },
                    ) {
                        clicked = Some(Pick::Project(project.uid.clone()));
                    }
                    index += 1;
                }
                more_line(ui, results.projects.more);
            }
            if !results.attendances.rows.is_empty() {
                heading(ui, "Atendimentos");
                for attendance in &results.attendances.rows {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-attendance", attendance.id),
                        on,
                        scroll_to_highlight,
                        false,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    let reference = if attendance.reference.is_empty() {
                                        "Sem referência"
                                    } else {
                                        attendance.reference.as_str()
                                    };
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(reference)
                                                .font(theme::font_strong(theme::SIZE_BODY)),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                    if !attendance.subject.is_empty() {
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(&attendance.subject)
                                                    .size(theme::SIZE_SMALL)
                                                    .color(p.muted),
                                            )
                                            .selectable(false)
                                            .truncate(),
                                        );
                                    }
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        widgets::pill(ui, attendance.status.clone(), Tone::Info);
                                    },
                                );
                            });
                        },
                    ) {
                        clicked = Some(Pick::Attendance(attendance.id));
                    }
                    index += 1;
                }
                more_line(ui, results.attendances.more);
            }
            if !results.resources.rows.is_empty() {
                heading(ui, "Recursos");
                for resource in &results.resources.rows {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-resource", &resource.uid),
                        on,
                        scroll_to_highlight,
                        !resource.active,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.vertical(|ui| {
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&resource.name)
                                                .font(theme::font_strong(theme::SIZE_BODY)),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(&resource.detail)
                                                .size(theme::SIZE_SMALL)
                                                .color(p.muted),
                                        )
                                        .selectable(false)
                                        .truncate(),
                                    );
                                });
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        if !resource.active {
                                            widgets::pill(ui, "Fora de uso", Tone::Neutral);
                                        }
                                    },
                                );
                            });
                        },
                    ) {
                        clicked = Some(Pick::Resource(resource.uid.clone()));
                    }
                    index += 1;
                }
                more_line(ui, results.resources.more);
            }
            if !results.resource_uses.rows.is_empty() {
                heading(ui, "Usos de recursos");
                for item in &results.resource_uses.rows {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-use", &item.uid),
                        on,
                        scroll_to_highlight,
                        false,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Min),
                                    |ui| {
                                        widgets::pill(ui, item.label.clone(), item.tone);
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Min),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&item.text).font(
                                                            theme::font_strong(theme::SIZE_BODY),
                                                        ),
                                                    )
                                                    .selectable(false)
                                                    .truncate(),
                                                );
                                            },
                                        );
                                    },
                                );
                            });
                        },
                    ) {
                        clicked = Some(Pick::ResourceUse(item.uid.clone()));
                    }
                    index += 1;
                }
                more_line(ui, results.resource_uses.more);
            }
            if !results.purged.rows.is_empty() {
                heading(ui, "Apagados de vez");
                purged_lines(ui, &results.purged);
            }
            if results.capture.is_some() || !results.commands.is_empty() {
                heading(ui, "Ações");
                if let (Some(capture), true) = (&results.capture, results.capture_first) {
                    if capture_row(ui, search, capture, index, scroll_to_highlight) {
                        clicked = Some(Pick::Capture(capture.clone()));
                    }
                    index += 1;
                }
                for command in &results.commands {
                    let on = search.highlight == Some(index);
                    if result_row(
                        ui,
                        ("gs-command", index),
                        on,
                        scroll_to_highlight,
                        false,
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = S2;
                                ui.label(
                                    RichText::new("›")
                                        .font(theme::font_strong(theme::SIZE_BODY))
                                        .color(p.primary),
                                );
                                ui.add(egui::Label::new(command.label()).selectable(false));
                                let shortcut = command.shortcut();
                                if !shortcut.is_empty() {
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Min),
                                        |ui| widgets::small_muted(ui, shortcut),
                                    );
                                }
                            });
                        },
                    ) {
                        clicked = Some(Pick::Command(*command));
                    }
                    index += 1;
                }
                if let (Some(capture), false) = (&results.capture, results.capture_first) {
                    if capture_row(ui, search, capture, index, scroll_to_highlight) {
                        clicked = Some(Pick::Capture(capture.clone()));
                    }
                }
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn commands_filter_ignoring_accents_and_the_prefix() {
        assert_eq!(commands("> projetos"), [Command::Projects]);
        assert_eq!(commands("> novo projeto"), [Command::NewProject]);
        assert_eq!(commands("").len(), Command::ALL.len());
        assert_eq!(commands(">").len(), Command::ALL.len());
        assert_eq!(commands("  >  ").len(), Command::ALL.len());
        assert_eq!(commands("> sincronizacao"), [Command::Settings]);
        assert_eq!(commands("SEMANA"), [Command::Week]);
        assert_eq!(commands("> guia"), [Command::Help]);
        assert_eq!(commands("> registro manual"), [Command::NewManual]);
        assert_eq!(commands("> nova reserva"), [Command::NewReservation]);
        assert_eq!(Command::NewReservation.label(), "Nova reserva");
        assert!(commands("> tarefa").contains(&Command::NewTask));
        assert!(commands("> tarefa").contains(&Command::Tasks));
        assert!(commands("> xyz").is_empty());
    }

    fn day(year: i32, month: u32, date: u32) -> chrono::NaiveDate {
        chrono::NaiveDate::from_ymd_opt(year, month, date).unwrap()
    }

    /// Friday, 20 November 2026.
    fn friday() -> chrono::NaiveDate {
        day(2026, 11, 20)
    }

    #[test]
    fn capture_reads_date_words_at_the_end() {
        let c = parse_capture(" conferir laudo hoje", friday());
        assert_eq!(c.title, "conferir laudo");
        assert_eq!(c.due, Some(friday()));
        assert_eq!(c.time, None);
        for word in ["amanhã", "amanha", "AMANHÃ"] {
            let c = parse_capture(&format!("ligar {word}"), friday());
            assert_eq!(
                (c.title.as_str(), c.due),
                ("ligar", Some(day(2026, 11, 21)))
            );
        }
    }

    #[test]
    fn capture_weekday_is_the_next_one_after_today() {
        // Today is a Friday: "sexta" means next week's.
        let due = |text: &str| parse_capture(text, friday()).due;
        assert_eq!(due("relatório mensal sexta"), Some(day(2026, 11, 27)));
        assert_eq!(due("x sexta-feira"), Some(day(2026, 11, 27)));
        assert_eq!(due("x sábado"), Some(day(2026, 11, 21)));
        assert_eq!(due("x sabado"), Some(day(2026, 11, 21)));
        assert_eq!(due("x domingo"), Some(day(2026, 11, 22)));
        assert_eq!(due("x segunda"), Some(day(2026, 11, 23)));
        assert_eq!(due("x Segunda-Feira"), Some(day(2026, 11, 23)));
        assert_eq!(due("x terça"), Some(day(2026, 11, 24)));
        assert_eq!(due("x terca-feira"), Some(day(2026, 11, 24)));
        assert_eq!(due("x quarta"), Some(day(2026, 11, 25)));
        assert_eq!(due("x quinta"), Some(day(2026, 11, 26)));
        assert_eq!(
            parse_capture("relatório mensal sexta", friday()).title,
            "relatório mensal"
        );
    }

    #[test]
    fn capture_typed_dates_roll_into_the_next_year() {
        let due = |text: &str| parse_capture(text, friday()).due;
        assert_eq!(due("revisar parecer 15/12"), Some(day(2026, 12, 15)));
        assert_eq!(due("x 20/11"), Some(day(2026, 11, 20)));
        // Already passed this year: next year.
        assert_eq!(due("x 10/11"), Some(day(2027, 11, 10)));
        assert_eq!(due("x 5/1"), Some(day(2027, 1, 5)));
        assert_eq!(due("x 15/12/2027"), Some(day(2027, 12, 15)));
        assert_eq!(due("x 31/02"), None);
        let c = parse_capture("revisar parecer 15/12", friday());
        assert_eq!(c.title, "revisar parecer");
    }

    #[test]
    fn capture_ignores_date_words_inside_the_title() {
        let c = parse_capture("conferir hoje o laudo", friday());
        assert_eq!(c.title, "conferir hoje o laudo");
        assert_eq!(c.due, None);
        let c = parse_capture("reunião 15/12 com a equipe", friday());
        assert_eq!(c.title, "reunião 15/12 com a equipe");
        assert_eq!(c.due, None);
        // A number that is not a date stays in the title.
        let c = parse_capture("ofício 123", friday());
        assert_eq!((c.title.as_str(), c.due), ("ofício 123", None));
    }

    #[test]
    fn capture_needs_a_title() {
        assert_eq!(parse_capture("hoje", friday()).title, "");
        assert_eq!(parse_capture("   ", friday()).title, "");
        assert!(capture_for("> hoje", friday()).is_none());
        assert!(capture_for(">", friday()).is_none());
        assert!(capture_for(">   ", friday()).is_none());
        assert!(capture_for("revisar", friday()).is_none(), "no >");
        assert!(capture_for("> revisar", friday()).is_some());
    }

    #[test]
    fn capture_reads_a_time_after_the_date() {
        let time = |h, m| chrono::NaiveTime::from_hms_opt(h, m, 0);
        for (text, expected) in [
            ("ligar para a secretaria amanhã 14:00", time(14, 0)),
            ("ligar para a secretaria amanhã 14h", time(14, 0)),
            ("ligar para a secretaria amanhã 14h30", time(14, 30)),
            ("ligar para a secretaria amanhã às 14h", time(14, 0)),
            ("ligar para a secretaria amanha as 9:05", time(9, 5)),
        ] {
            let c = parse_capture(text, friday());
            assert_eq!(c.title, "ligar para a secretaria", "{text}");
            assert_eq!(c.due, Some(day(2026, 11, 21)), "{text}");
            assert_eq!(c.time, expected, "{text}");
        }
        // A time alone, or a bare number, is not a deadline.
        let c = parse_capture("ligar 14:00", friday());
        assert_eq!(
            (c.title.as_str(), c.due, c.time),
            ("ligar 14:00", None, None)
        );
        let c = parse_capture("ligar amanhã 14", friday());
        assert_eq!((c.title.as_str(), c.due), ("ligar amanhã 14", None));
        let c = parse_capture("ligar amanhã 25:00", friday());
        assert_eq!((c.title.as_str(), c.due), ("ligar amanhã 25:00", None));
    }

    #[test]
    fn capture_row_shows_what_the_form_gets() {
        let c = capture_for("> revisar parecer 15/12", friday()).unwrap();
        assert_eq!(
            c.row_text(),
            "Nova tarefa: \"revisar parecer\" · prazo 15/12/2026"
        );
        assert_eq!(c.form_title(), "revisar parecer");
        assert_eq!(c.due_iso(), "2026-12-15");
        let c = capture_for(">ligar para a secretaria amanhã 14:00", friday()).unwrap();
        // The task has no deadline time: it stays in the title.
        assert_eq!(c.form_title(), "ligar para a secretaria 14:00");
        assert_eq!(
            c.row_text(),
            "Nova tarefa: \"ligar para a secretaria 14:00\" · prazo 21/11/2026"
        );
        let c = capture_for("> conferir laudo", friday()).unwrap();
        assert_eq!(c.row_text(), "Nova tarefa: \"conferir laudo\" · sem prazo");
        assert_eq!(c.due_iso(), "");
    }

    #[test]
    fn the_capture_row_is_first_unless_an_action_matches_the_text() {
        let capture = capture_for("> revisar parecer", friday());
        let first = GlobalSearch {
            results: Results {
                capture: capture.clone(),
                capture_first: true,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(first.results.total(), 1);
        assert!(
            matches!(first.pick_at(0), Some(Pick::Capture(ref c)) if c.title == "revisar parecer")
        );
        assert!(first.pick_at(1).is_none());
        let after = GlobalSearch {
            results: Results {
                commands: commands("> semana"),
                capture: capture_for("> semana", friday()),
                capture_first: false,
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(after.results.total(), 2);
        assert!(matches!(
            after.pick_at(0),
            Some(Pick::Command(Command::Week))
        ));
        assert!(matches!(after.pick_at(1), Some(Pick::Capture(_))));
        assert!(after.pick_at(2).is_none());
    }

    #[test]
    fn command_labels_are_unique() {
        let mut labels: Vec<&str> = Command::ALL.iter().map(|c| c.label()).collect();
        labels.sort_unstable();
        labels.dedup();
        assert_eq!(labels.len(), Command::ALL.len());
    }

    #[test]
    fn commands_come_after_the_records_in_the_keyboard_order() {
        let mut search = GlobalSearch::default();
        search.results.documents = Group::limited(vec![DocumentRow {
            id: 10,
            number: "N".into(),
            title: "T".into(),
            kind: None,
            categories: Vec::new(),
        }]);
        search.results.resource_uses = Group::limited(vec![ResourceUseRow {
            uid: "u1".into(),
            text: String::new(),
            tone: Tone::Info,
            label: String::new(),
        }]);
        search.results.commands = vec![Command::Week, Command::Help];
        assert_eq!(search.results.total(), 4);
        assert!(matches!(search.pick_at(0), Some(Pick::Document(10))));
        assert!(matches!(search.pick_at(1), Some(Pick::ResourceUse(ref u)) if u == "u1"));
        assert!(matches!(
            search.pick_at(2),
            Some(Pick::Command(Command::Week))
        ));
        assert!(matches!(
            search.pick_at(3),
            Some(Pick::Command(Command::Help))
        ));
        assert!(search.pick_at(4).is_none());
        // Arrows wrap over records and actions together.
        assert_eq!(move_highlight(Some(3), search.results.total(), 1), Some(0));
        assert_eq!(move_highlight(Some(0), search.results.total(), -1), Some(3));
    }

    #[test]
    fn with_only_commands_the_first_index_is_a_command() {
        let search = GlobalSearch {
            results: Results {
                commands: commands("> semana"),
                ..Default::default()
            },
            ..Default::default()
        };
        assert_eq!(search.results.total(), 1);
        assert!(matches!(
            search.pick_at(0),
            Some(Pick::Command(Command::Week))
        ));
        assert!(search.pick_at(1).is_none());
    }

    fn task(id: i64, title: &str, notes: &str, assignee: &str, done: bool) -> Task {
        let mut task = Task::new(1);
        task.id = id;
        task.title = title.to_owned();
        task.notes = notes.to_owned();
        task.assignee = assignee.to_owned();
        if done {
            task.status = "concluida".to_owned();
        }
        task
    }

    #[test]
    fn folding_drops_case_and_accents() {
        assert_eq!(fold("AÇÃO Média"), "acao media");
        assert_eq!(fold("Parecer Jurídico"), "parecer juridico");
    }

    #[test]
    fn tasks_match_on_title_notes_or_assignee_ignoring_accents() {
        let t = task(
            1,
            "Elaborar parecer",
            "Verificar o prazo",
            "Servidor A",
            false,
        );
        assert!(task_matches(&t, "parecer"));
        assert!(task_matches(&t, "verificar prazo"));
        assert!(task_matches(&t, "servidor a"));
        assert!(!task_matches(&t, "oficio"));
        let u = task(2, "Responder ofício", "", "", false);
        assert!(task_matches(&u, &fold("OFICIO")));
    }

    #[test]
    fn open_tasks_come_before_concluded_ones() {
        let list = vec![
            task(1, "Parecer antigo", "", "", true),
            task(2, "Parecer novo", "", "", false),
            task(3, "Outra coisa", "", "", false),
        ];
        let ids: Vec<i64> = matching_tasks(list, "parecer")
            .iter()
            .map(|t| t.id)
            .collect();
        assert_eq!(ids, [2, 1]);
    }

    #[test]
    fn attendances_match_on_reference_subject_observation_or_assignee() {
        let mut a = SaiopAttendance::new_manual();
        a.reference_raw = "ORG-ATD-2026/0007".to_owned();
        a.subject = "Solicitação de revisão".to_owned();
        a.observation = "Aguardando retorno".to_owned();
        a.assignee = "Servidor B".to_owned();
        assert!(attendance_matches(&a, "atd-2026/0007"));
        assert!(attendance_matches(&a, "solicitacao"));
        assert!(attendance_matches(&a, "retorno"));
        assert!(attendance_matches(&a, "servidor b"));
        assert!(!attendance_matches(&a, "inexistente"));
    }

    fn resource(uid: &str, name: &str, kind: &str, location: &str, tag: &str) -> Resource {
        Resource {
            uid: uid.into(),
            name: name.into(),
            kind: kind.into(),
            location: location.into(),
            identification: tag.into(),
            notes: "Chave com a recepção".into(),
            ..Resource::default()
        }
    }

    fn booking(uid: &str, status: UseStatus, start: &str, end: &str) -> ResourceUse {
        ResourceUse {
            uid: uid.into(),
            resource_uid: "r1".into(),
            who: "Servidor A".into(),
            sector: "Setor Jurídico".into(),
            purpose: "Reunião de equipe".into(),
            notes: "Levar o cabo".into(),
            start: start.into(),
            end: end.into(),
            status,
            ..ResourceUse::default()
        }
    }

    #[test]
    fn resources_match_on_name_location_or_identification_but_not_notes() {
        let r = resource(
            "r1",
            "Sala de reuniões do 2º andar",
            "sala",
            "Ala norte",
            "PAT-0042",
        );
        assert!(resource_matches(&r, "sala"));
        assert!(resource_matches(&r, "reunioes andar"));
        assert!(resource_matches(&r, "ala norte"));
        assert!(resource_matches(&r, "pat-0042"));
        assert!(!resource_matches(&r, "recepcao"));
        let p = resource("r2", "Projetor", "equipamento", "", "");
        assert!(
            !resource_matches(&p, "equipamento"),
            "the kind is not searched"
        );
        assert!(!resource_matches(&p, "sala"));
    }

    #[test]
    fn uses_match_on_resource_who_sector_or_purpose_but_not_notes() {
        let u = booking(
            "u1",
            UseStatus::Reserved,
            "2026-11-10T14:00",
            "2026-11-10T16:00",
        );
        assert!(resource_use_matches(&u, "Projetor", "projetor"));
        assert!(resource_use_matches(&u, "Projetor", "servidor a"));
        assert!(resource_use_matches(&u, "Projetor", "juridico"));
        assert!(resource_use_matches(&u, "Projetor", "reuniao equipe"));
        assert!(!resource_use_matches(&u, "Projetor", "cabo"));
    }

    #[test]
    fn old_closed_uses_stay_out_of_the_search_and_open_ones_come_first() {
        let resources = [resource("r1", "Projetor", "equipamento", "", "")];
        let uses = [
            booking(
                "old",
                UseStatus::Returned,
                "2026-06-01T09:00",
                "2026-06-01T10:00",
            ),
            booking(
                "recent",
                UseStatus::Returned,
                "2026-11-02T09:00",
                "2026-11-02T10:00",
            ),
            booking(
                "cancelled",
                UseStatus::Cancelled,
                "2026-08-20T09:00",
                "2026-08-20T10:00",
            ),
            booking(
                "open",
                UseStatus::Reserved,
                "2026-12-01T09:00",
                "2026-12-01T10:00",
            ),
            booking(
                "forgotten",
                UseStatus::InUse,
                "2026-01-01T09:00",
                "2026-01-01T10:00",
            ),
        ];
        let now = "2026-11-10T09:00";
        assert_eq!(closed_use_cutoff(now), "2026-08-12T09:00");
        let found: Vec<&str> = matching_uses(&uses, &resources, "projetor", now)
            .iter()
            .map(|(item, _)| item.uid.as_str())
            .collect();
        // Open ones by start, then closed ones, the latest first; the
        // returned use of June is older than 90 days and is left out, while
        // an old use still in use is not "closed".
        assert_eq!(found, ["forgotten", "open", "recent", "cancelled"]);
    }

    #[test]
    fn a_use_of_a_removed_resource_is_still_found() {
        let uses = [booking(
            "u1",
            UseStatus::Reserved,
            "2026-11-10T14:00",
            "2026-11-10T16:00",
        )];
        let found = matching_uses(&uses, &[], "recurso removido", "2026-11-10T09:00");
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn rows_of_resources_come_after_the_attendances() {
        let mut search = GlobalSearch::default();
        search.results.attendances = Group::limited(vec![AttendanceRow {
            id: 30,
            reference: "ORG-ATD-1".into(),
            subject: String::new(),
            status: "Em análise".into(),
        }]);
        search.results.resources = Group::limited(vec![ResourceRow {
            uid: "r1".into(),
            name: "Projetor".into(),
            detail: "Armário da recepção".into(),
            active: true,
        }]);
        search.results.resource_uses = Group::limited(vec![ResourceUseRow {
            uid: "u1".into(),
            text: "Projetor · Servidor A".into(),
            tone: Tone::Info,
            label: "Reservado".into(),
        }]);
        assert_eq!(search.results.total(), 3);
        assert!(matches!(search.pick_at(0), Some(Pick::Attendance(30))));
        assert!(matches!(search.pick_at(1), Some(Pick::Resource(ref u)) if u == "r1"));
        assert!(matches!(search.pick_at(2), Some(Pick::ResourceUse(ref u)) if u == "u1"));
        assert!(search.pick_at(3).is_none());
    }

    #[test]
    fn a_group_keeps_eight_rows_and_counts_the_rest() {
        let group = Group::limited((0..11).collect::<Vec<i32>>());
        assert_eq!(group.rows.len(), 8);
        assert_eq!(group.more, 3);
        let small = Group::limited(vec![1, 2]);
        assert_eq!((small.rows.len(), small.more), (2, 0));
        let exact = Group::limited((0..8).collect::<Vec<i32>>());
        assert_eq!(exact.more, 0);
    }

    #[test]
    fn the_highlight_moves_across_groups_and_wraps() {
        assert_eq!(move_highlight(None, 0, 1), None);
        assert_eq!(move_highlight(None, 5, 1), Some(0));
        assert_eq!(move_highlight(None, 5, -1), Some(4));
        assert_eq!(move_highlight(Some(4), 5, 1), Some(0));
        assert_eq!(move_highlight(Some(0), 5, -1), Some(4));
        assert_eq!(move_highlight(Some(2), 5, 1), Some(3));
    }

    #[test]
    fn rows_are_numbered_across_the_groups() {
        let mut search = GlobalSearch::default();
        search.results.documents = Group::limited(vec![DocumentRow {
            id: 10,
            number: "ORG-OFI-2026/00431".into(),
            title: "Ofício".into(),
            kind: None,
            categories: Vec::new(),
        }]);
        search.results.tasks = Group::limited(vec![TaskRow {
            id: 20,
            title: "Tarefa".into(),
            document: String::new(),
            standalone: false,
            due_date: String::new(),
            done: false,
            categories: Vec::new(),
        }]);
        search.results.attendances = Group::limited(vec![AttendanceRow {
            id: 30,
            reference: "ORG-ATD-1".into(),
            subject: String::new(),
            status: "Em análise".into(),
        }]);
        assert_eq!(search.results.total(), 3);
        assert!(matches!(search.pick_at(0), Some(Pick::Document(10))));
        assert!(matches!(search.pick_at(1), Some(Pick::Task(20))));
        assert!(matches!(search.pick_at(2), Some(Pick::Attendance(30))));
        assert!(search.pick_at(3).is_none());
    }

    fn project(
        uid: &str,
        name: &str,
        objective: &str,
        status: crate::projects::ProjectStatus,
    ) -> crate::projects::Project {
        crate::projects::Project {
            uid: uid.into(),
            name: name.into(),
            objective: objective.into(),
            status,
            ..Default::default()
        }
    }

    #[test]
    fn projects_are_found_by_name_and_objective_and_the_ones_going_come_first() {
        use crate::projects::ProjectStatus::{Arquivado, Ativo, Pausado};
        let list = vec![
            project("a", "Arquivo da reunião", "", Arquivado),
            project("b", "Reunião do Comitê", "Garantir auditório", Ativo),
            project(
                "c",
                "Quadro de pessoal",
                "Preparar a reunião de entrega",
                Pausado,
            ),
            project("d", "Outro assunto", "Nada a ver", Ativo),
        ];
        let found = |needle: &str| -> Vec<String> {
            matching_projects(list.clone(), &fold(needle))
                .into_iter()
                .map(|p| p.uid)
                .collect()
        };
        assert_eq!(
            found("reuniao"),
            ["b", "c", "a"],
            "name or objective; archived last"
        );
        assert_eq!(found("AUDITORIO"), ["b"], "ignoring case and accents");
        assert_eq!(found("reuniao entrega"), ["c"], "every word");
        assert!(found("zzz").is_empty());
    }

    #[test]
    fn a_project_row_is_picked_between_the_tasks_and_the_attendances() {
        let mut search = GlobalSearch::default();
        search.results.tasks = Group::limited(vec![TaskRow {
            id: 20,
            title: "Tarefa".into(),
            document: String::new(),
            standalone: false,
            due_date: String::new(),
            done: false,
            categories: Vec::new(),
        }]);
        search.results.projects = Group::limited(vec![ProjectRow {
            uid: "p1".into(),
            name: "Projeto".into(),
            objective: String::new(),
            status: crate::projects::ProjectStatus::Ativo,
        }]);
        search.results.attendances = Group::limited(vec![AttendanceRow {
            id: 30,
            reference: "ORG-ATD-1".into(),
            subject: String::new(),
            status: "Em análise".into(),
        }]);
        assert_eq!(search.results.total(), 3);
        assert!(matches!(search.pick_at(0), Some(Pick::Task(20))));
        assert!(matches!(search.pick_at(1), Some(Pick::Project(uid)) if uid == "p1"));
        assert!(matches!(search.pick_at(2), Some(Pick::Attendance(30))));
        assert!(matches!(search.pick_at(3), Some(Pick::Command(_))) || search.pick_at(3).is_none());
    }

    #[test]
    fn a_row_made_from_the_text_is_not_clickable_once_the_text_has_changed() {
        let capture = capture_for("> revisar parecer 15/12", friday()).unwrap();
        let pick = Pick::Capture(capture);
        // Edited and clicked at once: the row still shows the previous text.
        assert!(!pick_is_current(
            &pick,
            "> revisar laudo hoje",
            "> revisar parecer 15/12"
        ));
        assert!(!pick_is_current(
            &Pick::Command(Command::Week),
            "abc",
            "> semana"
        ));
        assert!(pick_is_current(
            &pick,
            "> revisar parecer 15/12",
            "> revisar parecer 15/12"
        ));
        // Rows of the library do not depend on the text they were found with.
        assert!(pick_is_current(&Pick::Document(1), "outro", "antigo"));
        // The capture is a pure parse: the text of an action or capture is
        // answered at once, a search of the library waits for the pause.
        assert!(is_command_text("> revisar"));
        assert!(is_command_text("  >"));
        assert!(is_command_text(""));
        assert!(!is_command_text("ofício 12"));
    }

    /// F6b (§6.1): a busca não acha um projeto na Lixeira, nem mostra a
    /// categoria que está lá.
    #[test]
    fn f6_the_search_leaves_out_the_lixeira() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = crate::storage::Store::open(&dir.path().join("a.sqlite3")).unwrap();
        let project = store
            .save_project(&crate::projects::Project::new("Projeto Sigma"))
            .unwrap()
            .uid;
        store
            .save_project(&crate::projects::Project::new("Sigma ativo"))
            .unwrap();
        let category = store
            .save_category(&crate::categories::Category {
                name: "Sigma".into(),
                ..Default::default()
            })
            .unwrap()
            .uid;
        store.delete_project(&project).unwrap();
        store.delete_category(&category).unwrap();
        let mut search = GlobalSearch {
            query: "sigma".into(),
            ..GlobalSearch::default()
        };
        search.run(&store, &std::collections::BTreeMap::new());
        let found: Vec<&str> = search
            .results
            .projects
            .rows
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        assert_eq!(found, ["Sigma ativo"]);
        assert!(!search.results.categories.iter().any(|c| c.uid == category));
    }

    #[test]
    fn running_the_search_makes_the_capture_row_of_the_current_text() {
        let store =
            crate::storage::Store::open(&tempfile::tempdir().unwrap().path().join("a.sqlite3"))
                .unwrap();
        let index = std::collections::BTreeMap::new();
        let mut search = GlobalSearch {
            query: "> revisar parecer".into(),
            ..GlobalSearch::default()
        };
        search.run(&store, &index);
        assert_eq!(
            search.results.capture.as_ref().unwrap().title,
            "revisar parecer"
        );
        // The text changes: the row is made again from it, at once.
        search.query = "> revisar laudo".into();
        assert!(is_command_text(&search.query) && search.query != search.searched);
        search.run(&store, &index);
        assert_eq!(
            search.results.capture.as_ref().unwrap().title,
            "revisar laudo"
        );
        assert_eq!(search.searched, search.query);
    }
}
