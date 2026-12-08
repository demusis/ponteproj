//! The Tarefas panel: list views, the task form, dependency marks and
//! attachments of a task.
#[derive(Clone)]
struct FormProjectionCache {
    stamp: Option<(i64, i64)>,
    task: crate::tasks::Task,
    period: Option<(chrono::NaiveDateTime, chrono::NaiveDateTime)>,
    title: String,
}

#[derive(Clone)]
struct FormImpactCache {
    stamp: Option<(i64, i64)>,
    task: crate::tasks::Task,
    today: chrono::NaiveDate,
    impact: crate::impact::Impact,
}

use crate::category_ui::CategoryFilter;
use crate::project_ui::ProjectFilter;
use crate::theme::{self, c, icon, S1, S2, S3, S4};
use crate::widgets::{self, Tone};
use crate::{categories::Category, model::TaskProposal, storage::Store, tasks::Task};
use eframe::egui::{self, RichText};
use std::collections::BTreeSet;

/// Said under the "Avisos antes do início" boxes: the individual notices are
/// part of the same switch as the daily summary (Ajustes ▸ Lembretes de
/// prazos) and are only shown while Ponte is running; one whose moment passed
/// more than five minutes ago, with Ponte closed, is not shown afterwards.
pub const REMINDER_FORM_HINT: &str = "O aviso aparece com o Ponte aberto; se perdido, aparece em Hoje ao reabrir. Ative “Ativar resumo diário e avisos das tarefas” em Ajustes ▸ Lembretes de prazos. O prazo de entrega é lembrado pelo resumo diário, também em Ajustes ▸ Lembretes de prazos.";

/// How the notes of a task made from an old-style suggestion begin.
pub const SUGGESTION_NOTE_MARKER: &str = "Sugestão da IA para revisão.";
/// How the notes of a task made from a proposal begin.
pub const PROPOSAL_NOTE_MARKER: &str = "Proposta da IA para revisão.";

/// The task a proposal describes, as the form shows it before "Salvar":
/// title, providência, priority, the deadline with its source (only when the
/// proposal has a checked date), the reason in the notes and the proposal's
/// id. The responsável stays empty: the model never chooses a person.
pub fn task_from_proposal(document_id: i64, proposal: &TaskProposal) -> Task {
    let mut task = Task::new(document_id);
    task.title = proposal.title.trim().to_owned();
    task.action = proposal.action.clone();
    task.priority = proposal.priority.clone();
    if let Some(date) = &proposal.due_date {
        task.due_date = date.clone();
        task.due_source = proposal.due_source.clone();
    }
    task.notes = if proposal.reason.trim().is_empty() {
        PROPOSAL_NOTE_MARKER.to_owned()
    } else {
        format!("{PROPOSAL_NOTE_MARKER}\nMotivo: {}", proposal.reason.trim())
    };
    task.proposal_id = proposal.id.clone();
    task
}

/// Views over the task list. The first four are the everyday ones; the rest
/// live under "Mais".
const VIEWS: [&str; 9] = [
    "Todas",
    "A triar",
    "Hoje",
    "Próximos 7 dias",
    "Atrasadas",
    "Aguardando",
    "Para começar",
    "Sem prazo",
    "Prontas para fazer",
];
const PRIMARY_VIEWS: [usize; 4] = [0, 2, 3, 4];
const SECONDARY_VIEWS: [usize; 5] = [8, 1, 5, 6, 7];
/// Width of the side panel with the task form.
const FORM_WIDTH: f32 = 420.0;
/// Narrowest the task form gets when the window is small.
const FORM_MIN_WIDTH: f32 = 340.0;
/// Below this width the Tarefas area stacks its header controls.
const NARROW_AREA: f32 = 620.0;
/// Room kept on the right of a row for the priority and deadline pills.
const PILLS_WIDTH: f32 = 170.0;
/// Size of the round conclude control of a row.
const CONTROL: f32 = 22.0;

/// "2026-11-07" → "07/11"; anything else as it is written.
fn short_date(iso: &str) -> String {
    chrono::NaiveDate::parse_from_str(iso.trim(), "%Y-%m-%d")
        .map(|d| d.format("%d/%m").to_string())
        .unwrap_or_else(|_| crate::labels::date(iso))
}

/// Icon and colour that say where a related task stands.
fn state_mark(task: &Task) -> (&'static str, egui::Color32) {
    if task.status == "concluida" {
        (icon::CHECK, c().muted)
    } else if task.overdue() {
        (icon::WARNING, c().danger)
    } else {
        (icon::CLOCK, c().warn)
    }
}

/// A clickable link naming a related task with its state; returns the task
/// when clicked, so the list can open it.
fn dependency_chip(ui: &mut egui::Ui, task: &Task) -> Option<Task> {
    let (mark, color) = state_mark(task);
    let mut text = RichText::new(format!("{mark} {}", task.title))
        .size(theme::SIZE_SMALL)
        .color(color);
    if task.status == "concluida" {
        text = text.strikethrough();
    }
    let response = ui
        .add(egui::Button::new(text).frame(false))
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(format!(
            "{}{} • clique para abrir",
            crate::tasks::status_label(&task.status),
            if task.due_date.is_empty() {
                String::new()
            } else {
                format!(" • prazo {}", crate::labels::date(&task.due_date))
            }
        ));
    response.clicked().then(|| task.clone())
}

/// Names of tasks for a tooltip: "A, B e C".
fn titles(tasks: &[&Task]) -> String {
    let names: Vec<&str> = tasks.iter().map(|t| t.title.as_str()).collect();
    match names.len() {
        0 => String::new(),
        1 => names[0].to_owned(),
        n => format!("{} e {}", names[..n - 1].join(", "), names[n - 1]),
    }
}

/// One line of the "Cadeia de dependências" block: state, title, "Abrir".
fn chain_row(ui: &mut egui::Ui, task: &Task, open: &mut Option<Task>) {
    ui.horizontal_wrapped(|ui| {
        ui.add_space(S3);
        let (mark, color) = state_mark(task);
        ui.label(RichText::new(mark).color(color));
        ui.label(&task.title);
        widgets::small_muted(
            ui,
            format!("• {}", crate::tasks::status_label(&task.status)),
        );
        if !task.due_date.is_empty() {
            widgets::small_muted(
                ui,
                format!("• prazo {}", crate::labels::date(&task.due_date)),
            );
        }
        if ui.add(widgets::quiet("Abrir")).clicked() {
            *open = Some(task.clone());
        }
    });
}

/// Two fields side by side; `frac` is the share of the left one.
fn two_columns(
    ui: &mut egui::Ui,
    frac: f32,
    left: impl FnOnce(&mut egui::Ui),
    right: impl FnOnce(&mut egui::Ui),
) {
    let gap = S3;
    let total = ui.available_width();
    let left_width = ((total - gap) * frac).floor();
    let right_width = total - gap - left_width;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        ui.allocate_ui_with_layout(
            egui::vec2(left_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(left_width);
                left(ui);
            },
        );
        ui.allocate_ui_with_layout(
            egui::vec2(right_width, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(right_width);
                right(ui);
            },
        );
    });
}

/// Orders of the list inside each group. "Mais recentes" is the local row
/// id, newest first: the order the tasks were recorded in this library. A
/// task received by synchronization may keep the order of the library it came
/// from (adopting a copy keeps its ids).
const SORTS: [&str; 4] = ["Prazo", "Prioridade", "Documento", "Mais recentes"];

type DocumentIndex<'a> = std::collections::HashMap<i64, &'a crate::model::DocumentSummary>;
type Contexts = std::collections::BTreeMap<i64, crate::work_context::WorkContext>;

/// What the library held at the last load, kept between frames.
#[derive(Default)]
struct Loaded {
    tasks: Vec<Task>,
    documents: Vec<crate::model::DocumentSummary>,
    attachment_counts: std::collections::BTreeMap<i64, usize>,
    contexts: Contexts,
    /// For each task (same order as `tasks`), the lowercase text a search
    /// looks into; built the first time someone searches after a load.
    haystacks: Option<Vec<String>>,
}

/// What the derived view depends on besides the loaded data itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct ViewKey {
    /// `Store::library_stamp` at the load of the data; `None` when it could
    /// not be read, and then the view is never taken for current.
    stamp: Option<(i64, i64)>,
    view: usize,
    /// Search text, trimmed and in lower case.
    query: String,
    show_done: bool,
    document: Option<i64>,
    categories: CategoryFilter,
    project: ProjectFilter,
    attrs: crate::task_filters::AttrFilter,
    unplanned_only: bool,
    sort: usize,
    /// The day the deadlines are compared with.
    today: String,
}

/// The list of one frame, derived from the loaded data and the controls:
/// the numbers on the chips (Todas, Hoje, Próximos 7 dias, Atrasadas) and the
/// tasks listed, as positions in `Loaded::tasks`, in the order they are shown.
#[derive(Default)]
struct Derived {
    key: ViewKey,
    counts: [usize; 4],
    visible: Vec<usize>,
}

/// The rules that narrow the list besides the chosen view.
struct Scope<'a> {
    document: Option<i64>,
    /// Search text, already in lower case; empty means no search.
    query: &'a str,
    show_done: bool,
    today: &'a str,
    week: &'a str,
    /// Categories the list is narrowed to (none chosen: no narrowing).
    categories: &'a CategoryFilter,
    /// The project the list is narrowed to (or to none).
    project: &'a ProjectFilter,
    /// Responsável, prioridade and situação the list is narrowed to.
    attrs: &'a crate::task_filters::AttrFilter,
}

/// The lowercase text a search looks into for a task: its own words, its
/// document's number and subject, and the work context of the document.
fn search_haystack(
    task: &Task,
    document: Option<&crate::model::DocumentSummary>,
    context: Option<&crate::work_context::WorkContext>,
) -> String {
    let extra = context
        .map(|c| {
            format!(
                "{} {} {} {} {}",
                c.subjects, c.document_type, c.purpose, c.process_number, c.sender
            )
        })
        .unwrap_or_default();
    format!(
        "{} {} {} {} {extra} {} {} {} {}",
        task.title,
        document.map(|d| d.document_number.as_str()).unwrap_or(""),
        document.map(|d| d.title.as_str()).unwrap_or(""),
        if task.document_id.is_none() {
            "sem documento avulsa"
        } else {
            ""
        },
        task.status,
        task.priority,
        task.action,
        task.assignee
    )
    .to_lowercase()
}

/// The search text of the task at `position`: the one built for the load
/// when there is one, otherwise built now.
fn haystack_of<'a>(
    haystacks: Option<&'a [String]>,
    position: usize,
    task: &Task,
    documents: &DocumentIndex,
    contexts: &Contexts,
) -> std::borrow::Cow<'a, str> {
    match haystacks.and_then(|all| all.get(position)) {
        Some(text) => std::borrow::Cow::Borrowed(text.as_str()),
        None => std::borrow::Cow::Owned(search_haystack(
            task,
            task.document_id.and_then(|id| documents.get(&id).copied()),
            task.document_id.and_then(|id| contexts.get(&id)),
        )),
    }
}

/// True when the task belongs to the document filter and the search text.
#[cfg(test)]
fn in_scope(
    task: &Task,
    document: Option<&crate::model::DocumentSummary>,
    context: Option<&crate::work_context::WorkContext>,
    scope: &Scope,
) -> bool {
    in_scope_with(task, scope, || {
        std::borrow::Cow::Owned(search_haystack(task, document, context))
    })
}

/// As [`in_scope`], with the search text given by `haystack` (called only
/// when there is a search and the other rules let the task through).
fn in_scope_with<'a>(
    task: &Task,
    scope: &Scope,
    haystack: impl FnOnce() -> std::borrow::Cow<'a, str>,
) -> bool {
    if scope
        .document
        .is_some_and(|id| task.document_id != Some(id))
    {
        return false;
    }
    if !scope.show_done && task.status == "concluida" {
        return false;
    }
    if !scope.categories.matches(&task.categories) {
        return false;
    }
    if !scope.project.matches(&task.project_uid) {
        return false;
    }
    if !scope.attrs.matches(task) {
        return false;
    }
    if scope.query.is_empty() {
        return true;
    }
    haystack().contains(scope.query)
}

/// True when the task belongs to the view with this index of `VIEWS`.
fn in_view(
    view: usize,
    task: &Task,
    context: Option<&crate::work_context::WorkContext>,
    deps: &crate::tasks::Dependencies,
    scope: &Scope,
) -> bool {
    let pending = task.status != "concluida";
    let due = task.due_date.as_str();
    match view {
        // Triage is about a document: a task without one never needs it.
        1 => {
            pending
                && task.document_id.is_some()
                && context.is_none_or(|c| c.purpose == "nao definido")
        }
        2 => pending && !due.is_empty() && due == scope.today,
        3 => pending && !due.is_empty() && due >= scope.today && due <= scope.week,
        4 => pending && !due.is_empty() && due < scope.today,
        5 => task.status == "aguardando",
        6 => {
            pending
                && ((!task.reminder_date.is_empty() && task.reminder_date.as_str() <= scope.today)
                    || (!task.scheduled_start.is_empty()
                        && task
                            .scheduled_start
                            .split('T')
                            .next()
                            .is_some_and(|date| date <= scope.today)))
        }
        7 => pending && due.is_empty(),
        8 => pending && !deps.is_blocked(task.id),
        _ => true,
    }
}

use crate::risk::planned_end_after_due;

fn reminder_options(offsets: &[u32]) -> Vec<(u32, String)> {
    let mut options = vec![
        (0, "No início".into()),
        (1440, "1 dia antes".into()),
        (10080, "7 dias antes".into()),
    ];
    let mut legacy: Vec<_> = offsets
        .iter()
        .copied()
        .filter(|v| ![0, 1440, 10080].contains(v))
        .collect();
    legacy.sort_unstable();
    legacy.dedup();
    for n in legacy {
        let text = if n % 1440 == 0 {
            format!("{} dias", n / 1440)
        } else if n % 60 == 0 {
            format!("{} {}", n / 60, if n == 60 { "hora" } else { "horas" })
        } else {
            format!("{n} min")
        };
        options.push((n, format!("{text} antes (antigo)")));
    }
    options
}

/// Counts shown on the chips: what each view would list under the current
/// document filter and search. Order: Todas, Hoje, Próximos 7 dias, Atrasadas.
#[cfg(test)]
fn view_counts(
    tasks: &[Task],
    documents: &DocumentIndex,
    contexts: &Contexts,
    deps: &crate::tasks::Dependencies,
    scope: &Scope,
) -> [usize; 4] {
    view_counts_filtered(tasks, documents, contexts, deps, scope, false)
}

#[cfg(test)]
fn view_counts_filtered(
    tasks: &[Task],
    documents: &DocumentIndex,
    contexts: &Contexts,
    deps: &crate::tasks::Dependencies,
    scope: &Scope,
    unplanned: bool,
) -> [usize; 4] {
    view_counts_with(tasks, documents, contexts, deps, scope, unplanned, None)
}

/// As [`view_counts_filtered`], with the search text of each task (same
/// order as `tasks`) when it was built already.
fn view_counts_with(
    tasks: &[Task],
    documents: &DocumentIndex,
    contexts: &Contexts,
    deps: &crate::tasks::Dependencies,
    scope: &Scope,
    unplanned: bool,
    haystacks: Option<&[String]>,
) -> [usize; 4] {
    let mut counts = [0; 4];
    for (position, task) in tasks.iter().enumerate() {
        if unplanned && (task.is_done() || !task.scheduled_start.is_empty()) {
            continue;
        }
        let context = task.document_id.and_then(|id| contexts.get(&id));
        if !in_scope_with(task, scope, || {
            haystack_of(haystacks, position, task, documents, contexts)
        }) {
            continue;
        }
        for (slot, view) in [0, 2, 3, 4].into_iter().enumerate() {
            if in_view(view, task, context, deps, scope) {
                counts[slot] += 1;
            }
        }
    }
    counts
}

/// Reorders a list already in dependency order for the chosen sort; the sort
/// is stable, so ties keep the dependency order.
fn sort_tasks<'a>(
    mut tasks: Vec<&'a Task>,
    sort: usize,
    documents: &DocumentIndex,
) -> Vec<&'a Task> {
    match sort {
        1 => tasks.sort_by_key(|t| match t.priority.as_str() {
            "urgente" => 0,
            "alta" => 1,
            "normal" | "" => 2,
            _ => 3,
        }),
        // Tasks without document come first, then by number.
        2 => tasks.sort_by_key(|t| {
            (
                t.document_id.is_some(),
                t.document_id
                    .and_then(|id| documents.get(&id))
                    .map(|d| d.document_number.to_lowercase())
                    .unwrap_or_default(),
            )
        }),
        // Newest first, by the local row id.
        3 => tasks.sort_by_key(|t| std::cmp::Reverse(t.id)),
        _ => {}
    }
    tasks
}

/// The sentence of an empty list, from why it is empty.
fn empty_text(query: &str, narrowed: bool, no_tasks: bool, view: usize, show_done: bool) -> String {
    if !query.trim().is_empty() {
        return format!("Nenhuma tarefa encontrada para “{}”.", query.trim());
    }
    if narrowed {
        return if view == 0 && !show_done {
            "Este documento não tem tarefas em aberto."
        } else {
            "Este documento não tem tarefas nesta visão."
        }
        .to_owned();
    }
    if no_tasks {
        return "Ainda não há tarefas. Cada documento importado ganha uma tarefa de triagem, e “Nova tarefa” cria uma tarefa sem documento."
            .to_owned();
    }
    match view {
        1 => "Nenhuma tarefa a triar.",
        2 => "Nenhuma tarefa para hoje.",
        3 => "Nenhuma tarefa nos próximos 7 dias.",
        4 => "Nenhuma tarefa atrasada.",
        5 => "Nenhuma tarefa aguardando.",
        6 => "Nenhuma tarefa para começar.",
        7 => "Nenhuma tarefa sem prazo.",
        8 => "Nenhuma tarefa pronta para fazer.",
        _ if show_done => "Nenhuma tarefa.",
        // Nothing is narrowing the list: say so, or it looks filtered.
        _ => "Não há nenhuma tarefa em aberto no acervo: a lista está completa, sem filtro.",
    }
    .to_owned()
}

/// What the list needs to draw its rows.
struct ListEnv<'a> {
    tasks: &'a [Task],
    documents: &'a [crate::model::DocumentSummary],
    deps: &'a crate::tasks::Dependencies<'a>,
    attachment_counts: &'a std::collections::BTreeMap<i64, usize>,
    focus_before: &'a [i64],
    focus_after: &'a [i64],
    today: &'a str,
    /// Task open in the form, and whether its edit is unsaved.
    editing: Option<i64>,
    editing_dirty: bool,
    /// Selection mode: rows show a checkbox and a tap toggles them.
    selecting: bool,
    selected: &'a BTreeSet<i64>,
    categories: &'a [Category],
    projects: &'a [crate::projects::Project],
    /// Uids of the projects in the Lixeira: a task keeps one (§6.1).
    projects_in_trash: &'a BTreeSet<String>,
}

/// What the person asked for in the list during this frame.
#[derive(Default)]
struct RowOut {
    select: Option<Task>,
    complete: Option<i64>,
    reopen: Option<i64>,
    /// A row to add to or take out of the selection.
    toggle: Option<i64>,
}

/// The square on the left of a row in selection mode, in place of the round
/// conclude control. Returns true when clicked.
fn select_control(ui: &mut egui::Ui, selected: bool) -> bool {
    let p = c();
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(CONTROL, CONTROL), egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let square = rect.shrink(2.0);
        let radius = egui::CornerRadius::same(5);
        if selected {
            painter.rect_filled(square, radius, p.primary);
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                icon::CHECK,
                theme::font(14.0),
                p.on_primary,
            );
        } else {
            let stroke = if response.hovered() {
                p.primary
            } else {
                p.muted
            };
            painter.rect(
                square,
                radius,
                p.surface,
                egui::Stroke::new(1.5, stroke),
                egui::StrokeKind::Inside,
            );
        }
    }
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(if selected {
            "Tirar da seleção"
        } else {
            "Selecionar esta tarefa"
        })
        .clicked()
}

/// The round control on the left of a row: concludes a pending task, reopens
/// a concluded one. Returns true when clicked.
fn conclude_control(
    ui: &mut egui::Ui,
    done: bool,
    enabled: bool,
    hint: &str,
    disabled_hint: &str,
) -> bool {
    let p = c();
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(egui::vec2(CONTROL, CONTROL), sense);
    let hovered = enabled && response.hovered();
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let center = rect.center();
        if done {
            painter.circle_filled(center, CONTROL / 2.0 - 1.0, p.ok);
            painter.text(
                center,
                egui::Align2::CENTER_CENTER,
                icon::CHECK,
                theme::font(14.0),
                p.on_primary,
            );
        } else {
            let (stroke, fill) = if hovered {
                (p.primary, p.primary_soft)
            } else if enabled {
                (p.muted, egui::Color32::TRANSPARENT)
            } else {
                (p.outline, egui::Color32::TRANSPARENT)
            };
            painter.circle(
                center,
                CONTROL / 2.0 - 1.5,
                fill,
                egui::Stroke::new(1.5, stroke),
            );
            if hovered {
                painter.text(
                    center,
                    egui::Align2::CENTER_CENTER,
                    icon::CHECK,
                    theme::font(14.0),
                    p.primary,
                );
            }
        }
    }
    let response = response.on_hover_cursor(egui::CursorIcon::PointingHand);
    if enabled {
        response.on_hover_text(hint).clicked()
    } else {
        response.on_hover_text(disabled_hint);
        false
    }
}

/// One task of the list. `first`/`last` round the corners of the card.
fn task_row(
    ui: &mut egui::Ui,
    env: &ListEnv,
    task: &Task,
    first: bool,
    last: bool,
    // True when a task this one waits for is right above it, in the same
    // group: only then the row is drawn hanging from it.
    nested: bool,
    out: &mut RowOut,
) {
    let p = c();
    let editing_this = env.editing == Some(task.id);
    let is_selected = env.selecting && env.selected.contains(&task.id);
    let pending = task.status != "concluida";
    let document = task
        .document_id
        .and_then(|id| env.documents.iter().find(|d| d.id == id));
    let level = usize::from(nested && env.deps.level(task.id) > 0);
    let indent = 18.0 * level as f32;
    let direct = env.deps.direct(task.id);
    let blockers = env.deps.open_blockers(task.id);
    let blocked = pending && !blockers.is_empty();
    let releases: Vec<&Task> = env
        .tasks
        .iter()
        .filter(|t| t.dependencies.contains(&task.id))
        .collect();
    let relation = if env.focus_before.contains(&task.id) {
        Some((p.warn, "Esta tarefa vem antes da tarefa aberta na ficha."))
    } else if env.focus_after.contains(&task.id) {
        Some((
            p.ok,
            "Esta tarefa vem depois da tarefa aberta na ficha: depende dela.",
        ))
    } else {
        None
    };

    // The row answers clicks on its empty parts. Its area is registered
    // before the content (from the last frame), so the controls inside stay
    // on top of it.
    let id = ui.make_persistent_id(("task-row", task.id));
    let cached: Option<egui::Rect> = ui.data(|d| d.get_temp(id));
    let row = cached.map(|rect| ui.interact(rect, id, egui::Sense::click()));
    let background = ui.painter().add(egui::Shape::Noop);

    let inner = egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(S3 as i8, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = S3;
                if indent > 0.0 {
                    ui.add_space(indent);
                }
                if env.selecting {
                    if select_control(ui, is_selected) {
                        out.toggle = Some(task.id);
                    }
                } else if pending {
                    let enabled = !(editing_this && env.editing_dirty) && !blocked;
                    let disabled_hint = if blocked {
                        format!("Conclua antes: {}", titles(&blockers))
                    } else {
                        "Salve ou cancele a edição desta tarefa antes de concluí-la.".to_owned()
                    };
                    if conclude_control(
                        ui,
                        false,
                        enabled,
                        "Conclui a tarefa. Nada é enviado ao SIGADOC.",
                        &disabled_hint,
                    ) {
                        out.complete = Some(task.id);
                    }
                } else if conclude_control(
                    ui,
                    true,
                    !(editing_this && env.editing_dirty),
                    "Reabrir esta tarefa",
                    "Salve ou cancele a edição desta tarefa antes de reabri-la.",
                ) {
                    out.reopen = Some(task.id);
                }
                let middle = (ui.available_width() - PILLS_WIDTH - S3).max(120.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(middle, 0.0),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| {
                        ui.set_width(middle);
                        ui.spacing_mut().item_spacing.y = S1;
                        ui.spacing_mut().interact_size.y = 18.0;
                        ui.spacing_mut().button_padding.y = 0.0;
                        let mut title = RichText::new(&task.title).font(theme::font_strong(theme::SIZE_BODY));
                        if !pending {
                            title = title.color(p.muted).strikethrough();
                        }
                        ui.add(egui::Label::new(title).selectable(false).wrap());
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = S1;
                            if let Some(d) = document.filter(|d| d.manual) {
                                let email = d.email;
                                widgets::pill(ui, if email { "E-mail" } else { "Manual" }, Tone::Warn)
                                    .on_hover_text(if email {
                                        "E-mail importado no Ponte, fora do SIGADOC."
                                    } else {
                                        "Registro criado no Ponte, fora do SIGADOC."
                                    });
                            }
                            let mut line = match (task.document_id, document) {
                                (None, _) => "Sem documento".to_owned(),
                                (Some(_), Some(d)) => format!("{} · {}", d.document_number, d.title),
                                (Some(_), None) => "documento".to_owned(),
                            };
                            if pending && task.status != "pendente" {
                                line.push_str(&format!(" · {}", crate::tasks::status_label(&task.status)));
                            }
                            if !task.assignee.trim().is_empty() {
                                line.push_str(&format!(" · {}", task.assignee.trim()));
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(line).size(theme::SIZE_SMALL).color(p.muted),
                                )
                                .selectable(false),
                            );
                            if level > 4 {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("· nível {level}"))
                                            .size(theme::SIZE_SMALL)
                                            .color(p.muted),
                                    )
                                    .selectable(false),
                                )
                                .on_hover_text("Posição na cadeia de dependências. O recuo da linha para no 4º nível.");
                            }
                            crate::category_ui::category_chips_compact(ui, &task.categories, env.categories, 3);
                            if let Some(project) = env
                                .projects
                                .iter()
                                .find(|p| !task.project_uid.is_empty() && p.uid == task.project_uid)
                            {
                                crate::project_ui::project_chip(ui, project);
                            } else if env.projects_in_trash.contains(&task.project_uid) {
                                crate::project_ui::trashed_project_chip(ui);
                            }
                            if let Some(count) = env.attachment_counts.get(&task.id) {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{} {count}", icon::CLIP))
                                            .size(theme::SIZE_SMALL)
                                            .color(p.muted),
                                    )
                                    .selectable(false),
                                )
                                .on_hover_text(format!("{} nesta tarefa", crate::labels::count(*count, "anexo", "anexos")));
                            }
                        });
                        if !direct.is_empty() {
                            let (color, text) = if blocked {
                                (
                                    p.warn,
                                    format!("{} de {} em aberto", blockers.len(), crate::labels::count(direct.len(), "anterior", "anteriores")),
                                )
                            } else if pending {
                                (p.ok, crate::labels::count(direct.len(), "anterior concluída", "anteriores concluídas"))
                            } else {
                                (p.muted, crate::labels::count(direct.len(), "anterior", "anteriores"))
                            };
                            let detail = direct
                                .iter()
                                .map(|d| format!("{} {}", state_mark(d).0, d.title))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = S1;
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(format!("{} {text}", icon::LINK))
                                            .size(theme::SIZE_SMALL)
                                            .color(color),
                                    )
                                    .selectable(false),
                                )
                                .on_hover_text(if blocked {
                                    format!("Só pode ser concluída depois de:\n{detail}")
                                } else {
                                    format!("Depende de:\n{detail}")
                                });
                                widgets::small_muted(ui, "depende de");
                                for dependency in &direct {
                                    if let Some(clicked) = dependency_chip(ui, dependency) {
                                        if env.selecting {
                                            out.toggle = Some(task.id);
                                        } else {
                                            out.select = Some(clicked);
                                        }
                                    }
                                }
                            });
                        }
                        if !releases.is_empty() {
                            ui.horizontal_wrapped(|ui| {
                                ui.spacing_mut().item_spacing.x = S1;
                                widgets::small_muted(ui, "libera a conclusão de")
                                    .on_hover_text("Tarefas que só podem ser concluídas depois desta.");
                                for next in &releases {
                                    if let Some(clicked) = dependency_chip(ui, next) {
                                        if env.selecting {
                                            out.toggle = Some(task.id);
                                        } else {
                                            out.select = Some(clicked);
                                        }
                                    }
                                }
                            });
                        }
                    },
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    if !pending {
                        widgets::pill(ui, "Concluída", Tone::Ok);
                    } else if task.due_date.is_empty() {
                        widgets::pill(ui, "Sem prazo", Tone::Neutral);
                    } else if task.overdue() {
                        widgets::pill(ui, format!("Atrasada · {}", short_date(&task.due_date)), Tone::Danger);
                    } else if task.due_date == env.today {
                        widgets::pill(ui, "Hoje", Tone::Warn);
                    } else {
                        widgets::pill(ui, short_date(&task.due_date), Tone::Info);
                    }
                    if task.priority != "normal" && !task.priority.is_empty() {
                        let tone = match task.priority.as_str() {
                            "urgente" => Tone::Danger,
                            "alta" => Tone::Warn,
                            _ => Tone::Neutral,
                        };
                        widgets::pill(ui, crate::labels::priority(&task.priority), tone);
                    }
                });
            });
        });

    let rect = inner.response.rect;
    ui.data_mut(|d| d.insert_temp(id, rect));
    let r = theme::RADIUS_CARD.saturating_sub(1);
    let rounding = egui::CornerRadius {
        nw: if first { r } else { 0 },
        ne: if first { r } else { 0 },
        sw: if last { r } else { 0 },
        se: if last { r } else { 0 },
    };
    let hovered = row.as_ref().is_some_and(|r| r.hovered());
    let fill = if editing_this || is_selected {
        Some(p.primary_soft)
    } else if hovered {
        Some(p.sunken)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter()
            .set(background, egui::Shape::rect_filled(rect, rounding, fill));
    }
    // Quiet dependency line and the mark of the tasks around the open one.
    if level > 0 {
        let x = rect.left() + S3 + indent - 9.0;
        ui.painter().vline(
            x,
            rect.y_range().shrink(6.0),
            egui::Stroke::new(2.0, p.primary.gamma_multiply(0.5)),
        );
    }
    if let Some((color, hint)) = relation {
        let bar = egui::Rect::from_min_max(
            rect.left_top(),
            egui::pos2(rect.left() + 3.0, rect.bottom()),
        );
        ui.painter().rect_filled(bar, 0.0, color);
        if let Some(row) = &row {
            row.clone().on_hover_text(hint);
        }
    }
    if !last {
        ui.painter().hline(
            rect.x_range(),
            rect.bottom(),
            egui::Stroke::new(1.0, p.outline),
        );
    }
    // The click only counts when the area it landed on is where this row
    // still is: after the list changes, last frame's area may belong to
    // another row's place.
    let in_place = cached.is_some_and(|old| (old.min - rect.min).length() < 1.0);
    if let Some(row) = row {
        if in_place && row.clicked() {
            if env.selecting {
                out.toggle = Some(task.id);
            } else {
                out.select = Some(task.clone());
            }
        }
    }
}

/// Actions on several tasks at once: what is changed, which tasks are
/// skipped and why, how it is undone and how the result reads. Every task
/// goes through the same store calls as a single change (fresh read, version
/// check, dependency rules); nothing here is a shortcut around them.
mod batch {
    use super::*;
    use std::collections::BTreeMap;

    /// Choices of the priority list, as the task form has them.
    pub const PRIORITIES: [&str; 4] = ["baixa", "normal", "alta", "urgente"];
    /// How long "Desfazer" stays on the result line.
    pub const UNDO_SECONDS: u64 = 30;

    /// What is asked of every selected task.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Change {
        Conclude,
        /// New deadline in ISO form; empty means "Sem prazo".
        Due(String),
        /// New assignee; empty means "sem responsável".
        Assignee(String),
        Priority(String),
        /// Adds a category (uid, name) to each task.
        AddCategory(String, String),
        /// Takes a category (uid, name) off each task.
        RemoveCategory(String, String),
        Trash,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Kind {
        Conclude,
        Due,
        Assignee,
        Priority,
        AddCategory,
        RemoveCategory,
        Trash,
        Undo,
    }

    impl Change {
        pub fn kind(&self) -> Kind {
            match self {
                Self::Conclude => Kind::Conclude,
                Self::Due(_) => Kind::Due,
                Self::Assignee(_) => Kind::Assignee,
                Self::Priority(_) => Kind::Priority,
                Self::AddCategory(..) => Kind::AddCategory,
                Self::RemoveCategory(..) => Kind::RemoveCategory,
                Self::Trash => Kind::Trash,
            }
        }
    }

    /// Why a task was left as it was.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Reason {
        AlreadyDone,
        Blocked,
        Missing,
        Changed,
        Same,
        /// The task already has the most categories an item may have.
        AtLimit,
        Refused(String),
    }

    /// The fields an action touched, which is all an undo puts back.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Touched {
        Status,
        Due,
        Assignee,
        Priority,
        Categories,
        /// A task changed as a side effect (the cascade of a conclusion):
        /// the whole previous state is put back.
        Whole,
        /// Moved to the Lixeira: undone by restoring it.
        Untrash,
    }

    #[derive(Clone, Debug)]
    pub struct UndoItem {
        pub id: i64,
        pub before: Task,
        pub touched: Touched,
        /// Version of the task right after the batch saved it.
        pub version: i64,
        /// The task as the batch left it: the undo writes only over this
        /// very task (the number alone never proves that nobody changed it
        /// since). `None`: as the version says.
        pub after: Option<Task>,
    }

    /// The task `id` as it is saved now.
    fn read_task(store: &Store, id: i64) -> Option<Task> {
        store
            .list_tasks()
            .ok()
            .and_then(|tasks| tasks.into_iter().find(|t| t.id == id))
    }

    pub struct Skip {
        pub id: i64,
        pub title: String,
        pub reason: Reason,
    }

    #[derive(Default)]
    pub struct Outcome {
        pub done: usize,
        pub skipped: Vec<Skip>,
        pub undo: Vec<UndoItem>,
        pub notes: Vec<String>,
    }

    /// Version and title of each selected task when the person was asked to
    /// confirm: a task that is not at this version when applying is left alone.
    pub type Snapshot = BTreeMap<i64, (i64, String)>;

    /// Reads the version and title of every selected task now.
    pub fn snapshot(store: &Store, selected: &BTreeSet<i64>, tasks: &[Task]) -> Snapshot {
        selected
            .iter()
            .map(|&id| {
                let title = tasks
                    .iter()
                    .find(|t| t.id == id)
                    .map(|t| t.title.clone())
                    .unwrap_or_default();
                (id, (version_of(store, id), title))
            })
            .collect()
    }

    /// Keeps only the selected ids that are still listed; true when some
    /// were dropped.
    pub fn retain_visible(selected: &mut BTreeSet<i64>, visible: &[i64]) -> bool {
        let before = selected.len();
        selected.retain(|id| visible.contains(id));
        selected.len() != before
    }

    /// Whether a task may take the change. `blocked`: a task it depends on is
    /// still open.
    pub fn eligibility(change: &Change, task: &Task, blocked: bool) -> Result<(), Reason> {
        match change {
            Change::Conclude if task.status == "concluida" => Err(Reason::AlreadyDone),
            Change::Conclude if blocked => Err(Reason::Blocked),
            Change::Due(due) if task.due_date == *due => Err(Reason::Same),
            Change::Assignee(name) if task.assignee.trim() == name.trim() => Err(Reason::Same),
            Change::Priority(priority) if task.priority == *priority => Err(Reason::Same),
            Change::AddCategory(uid, _) if task.categories.contains(uid) => Err(Reason::Same),
            Change::AddCategory(..) if !crate::category_ui::can_add(&task.categories) => {
                Err(Reason::AtLimit)
            }
            Change::RemoveCategory(uid, _) if !task.categories.contains(uid) => Err(Reason::Same),
            _ => Ok(()),
        }
    }

    /// Applies the change to the fields it touches.
    fn change_task(change: &Change, task: &mut Task) {
        match change {
            Change::Conclude => {
                task.status = "concluida".into();
                task.completed_at = None;
            }
            Change::Due(due) => {
                task.due_date = due.clone();
                // The origin quoted for the old date does not support the new one.
                task.due_source.clear();
            }
            Change::Assignee(name) => task.assignee = name.trim().to_owned(),
            Change::Priority(priority) => task.priority = priority.clone(),
            Change::AddCategory(uid, _) => task.categories.push(uid.clone()),
            Change::RemoveCategory(uid, _) => task.categories.retain(|u| u != uid),
            Change::Trash => {}
        }
    }

    fn touched(change: &Change) -> Touched {
        match change {
            Change::Conclude => Touched::Status,
            Change::Due(_) => Touched::Due,
            Change::Assignee(_) => Touched::Assignee,
            Change::Priority(_) => Touched::Priority,
            Change::AddCategory(..) | Change::RemoveCategory(..) => Touched::Categories,
            Change::Trash => Touched::Untrash,
        }
    }

    /// Puts back what an action touched, leaving the rest of the task as it is now.
    fn restore_fields(touched: Touched, from: &Task, to: &mut Task) {
        match touched {
            Touched::Status => {
                to.status = from.status.clone();
                to.completed_at = from.completed_at.clone();
            }
            Touched::Due => {
                to.due_date = from.due_date.clone();
                to.due_source = from.due_source.clone();
            }
            Touched::Assignee => to.assignee = from.assignee.clone(),
            Touched::Priority => to.priority = from.priority.clone(),
            Touched::Categories => to.categories = from.categories.clone(),
            Touched::Whole => *to = from.clone(),
            Touched::Untrash => {}
        }
    }

    /// Sorts a store refusal into a reason the result can explain.
    fn classify(error: &str) -> Reason {
        if error.contains("Conflito de edição") {
            Reason::Changed
        } else if error.contains("Conclua as tarefas anteriores") {
            Reason::Blocked
        } else {
            Reason::Refused(error.trim().to_owned())
        }
    }

    fn version_of(store: &Store, id: i64) -> i64 {
        store.item_version("task", id).map_or(-1, |v| v.version)
    }

    /// One task of the batch: `task` is as read at the start of the pass and
    /// `expected` the version the person confirmed. The version is compared
    /// right before the write (the save itself checks it again), so a write
    /// that landed since, from anywhere, is a refusal and never adopted.
    pub fn apply_one(
        store: &mut Store,
        task: &Task,
        expected: i64,
        blocked: bool,
        change: &Change,
    ) -> Result<UndoItem, Reason> {
        eligibility(change, task, blocked)?;
        let id = task.id;
        if *change == Change::Trash {
            let target = crate::trash::Target {
                kind: crate::trash::Kind::Task,
                id,
            };
            let plan = store
                .trash_plan(target.clone())
                .map_err(|e| Reason::Refused(e.to_string()))?;
            if let Some(blocker) = plan.blocker {
                return Err(Reason::Refused(blocker));
            }
            // `trash_item` takes no version: compare it here, just before.
            if version_of(store, id) != expected {
                return Err(Reason::Changed);
            }
            store
                .trash_item(target)
                .map_err(|e| Reason::Refused(e.to_string()))?;
            return Ok(UndoItem {
                id,
                before: task.clone(),
                touched: Touched::Untrash,
                version: 0,
                after: None,
            });
        }
        let mut changed = task.clone();
        change_task(change, &mut changed);
        store
            .save_task_checked(&changed, Some(expected))
            .map_err(|e| classify(&e.to_string()))?;
        Ok(UndoItem {
            id,
            before: task.clone(),
            touched: touched(change),
            version: version_of(store, id),
            after: read_task(store, id),
        })
    }

    /// Applies `change` to the tasks of `snapshot`. A task whose version is no
    /// longer the one confirmed is skipped, in every pass; one refused for a
    /// reason that a later task of the batch may lift (a dependency to
    /// conclude, a dependent to delete first) is tried again while the batch
    /// progresses. The task list is read once per pass and kept up to date
    /// with the batch's own writes; it is read again only when concluding a
    /// task may have concluded selected tasks of other documents by cascade.
    pub fn apply_batch(store: &mut Store, snapshot: &Snapshot, change: &Change) -> Outcome {
        let mut out = Outcome::default();
        let title_of = |id: i64| {
            snapshot
                .get(&id)
                .map(|(_, title)| title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| "tarefa sem título".to_owned())
        };
        let before_all: BTreeMap<i64, Task> = store
            .list_tasks()
            .unwrap_or_default()
            .into_iter()
            .map(|t| (t.id, t))
            .collect();
        let mut list: Vec<Task> = before_all.values().cloned().collect();
        let mut pending = Vec::new();
        for (&id, (version, _)) in snapshot {
            if !before_all.contains_key(&id) {
                out.skipped.push(Skip {
                    id,
                    title: title_of(id),
                    reason: Reason::Missing,
                });
            } else if version_of(store, id) != *version {
                out.skipped.push(Skip {
                    id,
                    title: title_of(id),
                    reason: Reason::Changed,
                });
            } else {
                pending.push(id);
            }
        }
        // Selected tasks concluded by the cascade of this very batch.
        let mut cascaded: BTreeSet<i64> = BTreeSet::new();
        let mut first_pass = true;
        loop {
            if !first_pass {
                list = store.list_tasks().unwrap_or_default();
            }
            first_pass = false;
            let mut progress = false;
            let mut retry = Vec::new();
            for id in std::mem::take(&mut pending) {
                if cascaded.contains(&id) {
                    continue;
                }
                let result = match list.iter().find(|t| t.id == id) {
                    None => Err(Reason::Missing),
                    Some(task) => {
                        let blocked = crate::tasks::Dependencies::new(&list).is_blocked(id);
                        apply_one(store, task, snapshot[&id].0, blocked, change)
                    }
                };
                match result {
                    Ok(item) => {
                        progress = true;
                        out.done += 1;
                        let document = item.before.document_id;
                        out.undo.push(item);
                        // Keep the list as the store now is.
                        if *change == Change::Trash {
                            list.retain(|t| t.id != id);
                        } else if let Some(task) = list.iter_mut().find(|t| t.id == id) {
                            change_task(change, task);
                        }
                        // The last open task of a document concluded: the
                        // pieces joined to it may have been concluded too.
                        let unsettled = |other: &i64| {
                            !out.undo.iter().any(|u| u.id == *other)
                                && !out.skipped.iter().any(|s| s.id == *other)
                        };
                        if *change == Change::Conclude
                            && document.is_some()
                            && !list
                                .iter()
                                .any(|t| t.document_id == document && t.status != "concluida")
                            && snapshot.keys().filter(|o| unsettled(o)).any(|o| {
                                list.iter()
                                    .find(|t| t.id == *o)
                                    .is_some_and(|t| t.document_id != document)
                            })
                        {
                            let fresh = store.list_tasks().unwrap_or_default();
                            let found: Vec<i64> = snapshot
                                .keys()
                                .copied()
                                .filter(|o| unsettled(o))
                                .filter(|o| {
                                    let now = fresh.iter().find(|t| t.id == *o);
                                    let was = list.iter().find(|t| t.id == *o);
                                    matches!((now, was), (Some(n), Some(w))
                                        if n.status == "concluida" && w.status != "concluida")
                                })
                                .collect();
                            for other in found {
                                if let Some(before) = before_all.get(&other) {
                                    out.done += 1;
                                    out.undo.push(UndoItem {
                                        id: other,
                                        before: before.clone(),
                                        touched: Touched::Whole,
                                        version: version_of(store, other),
                                        after: fresh.iter().find(|t| t.id == other).cloned(),
                                    });
                                    cascaded.insert(other);
                                }
                            }
                            list = fresh;
                        }
                    }
                    Err(reason) => {
                        let again = matches!(
                            (&reason, change),
                            (Reason::Blocked, Change::Conclude)
                                | (Reason::Refused(_), Change::Trash)
                        );
                        if again {
                            retry.push((id, reason));
                        } else {
                            out.skipped.push(Skip {
                                id,
                                title: title_of(id),
                                reason,
                            });
                        }
                    }
                }
            }
            retry.retain(|(id, _)| !cascaded.contains(id));
            if retry.is_empty() || !progress {
                for (id, reason) in retry {
                    out.skipped.push(Skip {
                        id,
                        title: title_of(id),
                        reason,
                    });
                }
                break;
            }
            pending = retry.into_iter().map(|(id, _)| id).collect();
        }
        // Other tasks concluded as a side effect (cascade) are part of what
        // the undo puts back: compared once, after the last write.
        if *change == Change::Conclude {
            for task in store.list_tasks().unwrap_or_default() {
                if out.undo.iter().any(|u| u.id == task.id) {
                    continue;
                }
                if let Some(before) = before_all.get(&task.id) {
                    if before.status != task.status {
                        out.undo.push(UndoItem {
                            id: task.id,
                            before: before.clone(),
                            touched: Touched::Whole,
                            version: version_of(store, task.id),
                            after: Some(task.clone()),
                        });
                    }
                }
            }
        }
        out.notes = store.take_cascade_notes();
        out
    }

    /// Puts back what the batch changed, task by task. One changed again
    /// since is skipped: the task saved now is compared with the one the
    /// batch left, right before each write (the same content with another
    /// version is only the version that moved: undone on it; another
    /// content, even on the version the batch left, is an edit of someone
    /// and is kept). The task list is read once.
    pub fn undo_batch(store: &mut Store, items: &[UndoItem]) -> Outcome {
        let mut out = Outcome::default();
        let list = store.list_tasks().unwrap_or_default();
        for item in items.iter().rev() {
            let skip = |reason| Skip {
                id: item.id,
                title: item.before.title.clone(),
                reason,
            };
            if item.touched == Touched::Untrash {
                let target = crate::trash::Target {
                    kind: crate::trash::Kind::Task,
                    id: item.id,
                };
                match store.restore_item(target) {
                    Ok(_) => out.done += 1,
                    Err(e) => out.skipped.push(skip(Reason::Refused(e.to_string()))),
                }
                continue;
            }
            let Some(mut task) = list.iter().find(|t| t.id == item.id).cloned() else {
                out.skipped.push(skip(Reason::Missing));
                continue;
            };
            let now = version_of(store, item.id);
            let unchanged = match &item.after {
                Some(after) => super::same_task_read(after, &task),
                None => now == item.version,
            };
            if !unchanged {
                out.skipped.push(skip(Reason::Changed));
                continue;
            }
            restore_fields(item.touched, &item.before, &mut task);
            match store.save_task_checked(&task, Some(now)) {
                Ok(_) => out.done += 1,
                Err(e) => out.skipped.push(skip(classify(&e.to_string()))),
            }
        }
        out.notes = store.take_cascade_notes();
        out
    }

    fn plural(n: usize, one: &str, many: &str) -> String {
        crate::labels::count(n, one, many)
    }

    /// "«A», «B» e «C»" for up to three titles, then "«A», «B», «C» e mais N".
    fn title_list(titles: &[&str]) -> String {
        let quoted: Vec<String> = titles.iter().map(|t| format!("«{t}»")).collect();
        match quoted.len() {
            0 => String::new(),
            1 => quoted[0].clone(),
            2 | 3 => format!(
                "{} e {}",
                quoted[..quoted.len() - 1].join(", "),
                quoted[quoted.len() - 1]
            ),
            n => format!("{} e mais {}", quoted[..3].join(", "), n - 3),
        }
    }

    fn fail_phrase(kind: Kind, k: usize) -> &'static str {
        match (kind, k == 1) {
            (Kind::Conclude, true) => "não pôde ser concluída",
            (Kind::Conclude, false) => "não puderam ser concluídas",
            (Kind::Trash, true) => "não pôde ser excluída",
            (Kind::Trash, false) => "não puderam ser excluídas",
            (Kind::Undo, true) => "não pôde ser desfeita",
            (Kind::Undo, false) => "não puderam ser desfeitas",
            (_, true) => "não foi alterada",
            (_, false) => "não foram alteradas",
        }
    }

    fn reason_text(reason: &Reason, kind: Kind, k: usize) -> String {
        let one = k == 1;
        let text = match reason {
            Reason::AlreadyDone => {
                if one {
                    "já está concluída"
                } else {
                    "já estão concluídas"
                }
            }
            Reason::Blocked => {
                if one {
                    "depende de uma tarefa em aberto"
                } else {
                    "dependem de tarefas em aberto"
                }
            }
            Reason::Missing => {
                if one {
                    "está na Lixeira ou não existe mais"
                } else {
                    "estão na Lixeira ou não existem mais"
                }
            }
            Reason::Changed if kind == Kind::Undo => {
                if one {
                    "foi alterada depois da ação em lote"
                } else {
                    "foram alteradas depois da ação em lote"
                }
            }
            Reason::Changed => {
                if one {
                    "foi alterada depois da seleção"
                } else {
                    "foram alteradas depois da seleção"
                }
            }
            Reason::Same => match (kind, one) {
                (Kind::Due, true) => "já tem esse prazo",
                (Kind::Due, false) => "já têm esse prazo",
                (Kind::Assignee, true) => "já tem esse responsável",
                (Kind::Assignee, false) => "já têm esse responsável",
                (Kind::AddCategory, true) => "já tem essa categoria",
                (Kind::AddCategory, false) => "já têm essa categoria",
                (Kind::RemoveCategory, true) => "não tem essa categoria",
                (Kind::RemoveCategory, false) => "não têm essa categoria",
                (_, true) => "já tem essa prioridade",
                (_, false) => "já têm essa prioridade",
            },
            Reason::AtLimit => {
                if one {
                    "já tem 10 categorias"
                } else {
                    "já têm 10 categorias"
                }
            }
            Reason::Refused(message) => {
                return format!("— {}", message.trim().trim_end_matches('.'));
            }
        };
        text.to_owned()
    }

    /// The sentence that says what was done to `n` tasks.
    pub fn done_sentence(change: &Change, n: usize) -> String {
        match change {
            Change::Conclude => plural(n, "tarefa concluída", "tarefas concluídas"),
            Change::Due(due) if due.is_empty() => {
                plural(n, "tarefa ficou sem prazo", "tarefas ficaram sem prazo")
            }
            Change::Due(due) => format!(
                "{} {}",
                plural(
                    n,
                    "tarefa com o prazo mudado para",
                    "tarefas com o prazo mudado para"
                ),
                crate::labels::date(due)
            ),
            Change::Assignee(name) if name.trim().is_empty() => plural(
                n,
                "tarefa ficou sem responsável",
                "tarefas ficaram sem responsável",
            ),
            Change::Assignee(name) => format!(
                "{} {}",
                plural(n, "tarefa atribuída a", "tarefas atribuídas a"),
                name.trim()
            ),
            Change::Priority(priority) => format!(
                "{} {}",
                plural(n, "tarefa com prioridade", "tarefas com prioridade"),
                crate::labels::priority(priority)
            ),
            Change::AddCategory(_, name) => format!(
                "{} «{name}»",
                plural(n, "tarefa com a categoria", "tarefas com a categoria")
            ),
            Change::RemoveCategory(_, name) => format!(
                "{} «{name}»",
                plural(n, "tarefa sem a categoria", "tarefas sem a categoria")
            ),
            Change::Trash => plural(n, "tarefa excluída", "tarefas excluídas"),
        }
    }

    /// The text of the result line: what was done, then one line per reason
    /// for the tasks left as they were, and the notes of the store. `change`
    /// is `None` for an undo; `undone_trash` says it restored deleted tasks.
    pub fn message(change: Option<&Change>, undone_trash: bool, out: &Outcome) -> String {
        let kind = change.map_or(Kind::Undo, Change::kind);
        let mut head = match (change, out.done) {
            (Some(_), 0) => "Nada foi alterado.".to_owned(),
            (None, 0) => "Nada foi desfeito.".to_owned(),
            (Some(change), n) => format!("{}.", done_sentence(change, n)),
            (None, n) if undone_trash => format!(
                "{} da Lixeira.",
                plural(n, "tarefa restaurada", "tarefas restauradas")
            ),
            (None, n) => format!("Alteração desfeita em {}.", plural(n, "tarefa", "tarefas")),
        };
        if out.done > 0 && matches!(change, Some(Change::Trash)) {
            head.push_str(if out.done == 1 {
                " Ela está na Lixeira (Ajustes ▸ Lixeira)."
            } else {
                " Estão na Lixeira (Ajustes ▸ Lixeira)."
            });
        }
        let mut lines = vec![head];
        let mut groups: Vec<(&Reason, Vec<&str>)> = Vec::new();
        for skip in &out.skipped {
            match groups
                .iter_mut()
                .find(|(reason, _)| **reason == skip.reason)
            {
                Some((_, titles)) => titles.push(&skip.title),
                None => groups.push((&skip.reason, vec![&skip.title])),
            }
        }
        for (reason, titles) in groups {
            if *reason == Reason::AtLimit {
                let k = titles.len();
                lines.push(format!(
                    "{} {} 10 categorias e {} como {}: {}.",
                    plural(k, "tarefa", "tarefas"),
                    if k == 1 { "já tinha" } else { "já tinham" },
                    if k == 1 { "ficou" } else { "ficaram" },
                    if k == 1 { "estava" } else { "estavam" },
                    title_list(&titles)
                ));
                continue;
            }
            lines.push(format!(
                "{} {}: {} {}.",
                titles.len(),
                fail_phrase(kind, titles.len()),
                title_list(&titles),
                reason_text(reason, kind, titles.len())
            ));
        }
        for note in &out.notes {
            lines.push(format!("• {note}"));
        }
        lines.join("\n")
    }
}

/// Something the person asked for while another task edit was still unsaved.
/// The panel never honours it by itself: the app asks what to do with the
/// pending edit first and then calls `focus_task` / `start_new`.
// One intent at a time is held while the app asks what to do with an
// unsaved edit; its size does not matter.
#[allow(clippy::large_enum_variant)]
#[derive(Clone, Debug, PartialEq)]
pub enum Intent {
    /// Open this task in the form.
    Open(Task),
    /// Start a blank task for this document, or without document (`None`).
    New(Option<i64>),
}

/// Which action of the bar is waiting for its confirmation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskKind {
    Conclude,
    Due,
    Assignee,
    Priority,
    AddCategory,
    RemoveCategory,
    Trash,
}

/// A confirmation open in the action bar.
struct Ask {
    kind: AskKind,
    snapshot: batch::Snapshot,
}

/// What the person chose in the action bar during this frame.
enum BarAction {
    /// Open the confirmation of an action.
    Ask(AskKind),
    /// Confirmed: apply this change to the tasks of the open confirmation.
    Apply(batch::Change),
    Cancel,
    Undo,
    CloseResult,
}

/// What puts the last batch back, for a short while.
struct BatchUndo {
    at: std::time::Instant,
    items: Vec<batch::UndoItem>,
    trash: bool,
}

/// Puts a removed checklist step back where it was (or at the end, when the
/// list got shorter meanwhile).
fn restore_step(list: &mut Vec<(bool, String)>, index: usize, step: (bool, String)) {
    list.insert(index.min(list.len()), step);
}

/// The fields of the filters (all but the view).
const FILTER_FIELDS: [crate::task_filters::Field; 5] = [
    crate::task_filters::Field::Categories,
    crate::task_filters::Field::Project,
    crate::task_filters::Field::Assignee,
    crate::task_filters::Field::Priority,
    crate::task_filters::Field::Status,
];

/// What the program does to the view and the filters when it shows a task
/// from elsewhere: lifts the filters that would hide `task` (only those) and,
/// for a navigation, goes back to the view "Todas".
#[derive(Clone)]
struct NavTarget {
    task: Option<Task>,
    reset_view: bool,
}

/// A chip that opens a list of choices (label, chosen); gives the position of
/// the one clicked. `current` is the choice on, shown on the chip.
fn choice_chip(
    ui: &mut egui::Ui,
    id_salt: &str,
    title: &str,
    hover: &str,
    current: Option<&str>,
    options: &[(String, bool)],
) -> Option<usize> {
    let id = ui.make_persistent_id(("task-attr-filter", id_salt));
    let label = match current {
        None => format!("{title} {}", icon::DOWN),
        Some(name) => {
            let short: String = if name.chars().count() > 18 {
                format!("{}…", name.chars().take(17).collect::<String>())
            } else {
                name.to_owned()
            };
            format!("{title} · {short} {}", icon::DOWN)
        }
    };
    let button = widgets::chip(ui, current.is_some(), label).on_hover_text(hover);
    let mut chosen = None;
    egui::Popup::from_toggle_button_response(&button)
        .id(id)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            ui.set_width(220.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .id_salt(id.with("scroll"))
                .show(ui, |ui| {
                    for (index, (text, on)) in options.iter().enumerate() {
                        if ui.selectable_label(*on, text).clicked() {
                            chosen = Some(index);
                        }
                    }
                });
        });
    chosen
}

#[derive(Default)]
pub struct TaskPanel {
    /// Categories the list is narrowed to.
    category_filter: CategoryFilter,
    /// The project the list is narrowed to, or to none.
    project_filter: ProjectFilter,
    /// Responsável, prioridade and situação the list is narrowed to.
    attrs: crate::task_filters::AttrFilter,
    /// The preferences of this computer were read (at the first frame).
    prefs_loaded: bool,
    /// What the preferences file holds (`None`: not read yet).
    prefs_saved: Option<crate::task_filters::Saved>,
    /// The person's own choice, field by field: what is written. The
    /// controls show the effective state, which can differ for a while when
    /// the program lifts a filter that would hide a task it shows.
    prefs_choice: crate::task_filters::Saved,
    /// The controls as they were when `prefs_choice` was last brought up to
    /// date: a field that differs now was changed by the person.
    prefs_seen: crate::task_filters::Saved,
    /// What the program did to the view and the filters before the
    /// preferences were read; it is applied over them.
    nav_pending: Vec<NavTarget>,
    unplanned_only: bool,
    /// "Gerenciar categorias…" was clicked; the app opens Ajustes.
    open_categories: bool,
    draft: Option<Task>,
    original: Option<Task>,
    /// Last step removed from the checklist of the open task (task id,
    /// position, step), for "Desfazer remoção".
    removed_step: Option<(i64, usize, (bool, String))>,
    base_version: Option<i64>,
    /// The open task was changed elsewhere after the form read it: the
    /// version there now, until the person chooses what to keep.
    conflict: Option<EditConflict>,
    show_done: bool,
    query: String,
    message: String,
    message_is_error: bool,
    view: usize,
    /// The list is narrowed to this document only when the person asked for
    /// it; the area otherwise opens with every task.
    document_filter: Option<i64>,
    /// Order of the list inside each group (index of `SORTS`).
    sort: usize,
    /// What the store returned at the last frame (its reads are memoized).
    data: Loaded,
    /// `Store::library_stamp` when `data` was read; the data is read again
    /// only when it differs (`None`: read at the next frame).
    loaded_stamp: Option<(i64, i64)>,
    /// The list derived from `data` and the controls (see `Derived`).
    derived: Option<Derived>,
    load_error: Option<String>,
    /// Give the keyboard focus to the search box / the title at the next frame.
    focus_search: bool,
    focus_title: bool,
    /// The task as it was before the last conclusion, until the app takes it.
    concluded: Option<Task>,
    trash_requested: Option<crate::trash::Target>,
    /// "Anexos" block of the task being edited.
    attachments: crate::attachments::AttachmentsPanel,
    /// Action refused because of the unsaved edit; the app resolves it.
    blocked: Option<Intent>,
    /// Document the person wants to read without leaving the form.
    consult_requested: Option<i64>,
    /// A use of a resource to open, or a new one to start, in Recursos.
    use_request: Option<crate::resources_ui::UseRequest>,
    /// "Abrir" clicked in the dependency chain of the form.
    open_task_requested: Option<Task>,
    /// The form shows the document search (to choose the document of a new
    /// task or to move the open one).
    picking: bool,
    doc_picker: crate::doc_picker::DocumentPicker,
    /// "Desvincular do documento" waits for its confirmation.
    confirm_unlink: bool,
    /// Selection mode ("Selecionar"): tasks chosen by id for an action on
    /// several at once.
    selecting: bool,
    selected: BTreeSet<i64>,
    /// The confirmation open in the action bar, with the versions the tasks
    /// had when it opened.
    batch_ask: Option<Ask>,
    /// What the person typed or chose in the confirmation.
    batch_due: String,
    batch_due_clear: bool,
    batch_assignee: String,
    batch_assignee_clear: bool,
    batch_priority: String,
    /// Uid of the category chosen in the confirmation (add or remove).
    batch_category: String,
    /// Result line of the last batch, and what undoes it until it expires.
    batch_result: Option<(String, Tone)>,
    batch_undo: Option<BatchUndo>,
    /// A batch or its undo changed tasks (the app may refresh other areas).
    batch_changed: bool,
    /// A background job runs (set by the app): deleting waits.
    busy: bool,
    /// Development only: keeps "Mais detalhes" open for the picture.
    #[cfg(feature = "shots")]
    shots_details: bool,
    /// Development only: how far the form is scrolled in the pictures.
    #[cfg(feature = "shots")]
    shots_form_scroll: f32,
    /// Development only: scroll of the list, to picture its lower groups.
    #[cfg(feature = "shots")]
    shots_scroll: f32,
}
/// True when `task` is still exactly what "Nova tarefa" proposes. The blank
/// gets a fresh uid on every call, so the uid is not compared.
fn is_untouched_blank(task: &Task) -> bool {
    *task
        == Task {
            uid: task.uid.clone(),
            // "Nova tarefa neste projeto" starts with the project chosen.
            project_uid: task.project_uid.clone(),
            ..Task::blank(task.document_id)
        }
}

/// The task as it is saved now, when it changed after the form read it.
#[derive(Clone, Debug)]
pub struct EditConflict {
    /// The task as saved now.
    pub current: Task,
    /// Its version now (the one a save must expect).
    pub version: i64,
    /// What was changed there (names of the fields of the form).
    pub changed_there: Vec<&'static str>,
    /// Who saved it and when, as the conflict sentence says it.
    pub by: String,
    /// When all that differs is a category or the project of the task
    /// deleted meanwhile (here, in Ajustes, or on another device): what
    /// was deleted, said as such instead of an edit of another computer.
    pub gone: Option<&'static str>,
}

/// Whether the task saved now (`current`) says what the form read
/// (`read`). The moment of a conclusion is the store's own stamp: when both
/// are concluded, a different moment is no edit of anyone (a change queued
/// by an older Ponte, or the cascade of a conclusion, stamps it again when
/// it is replayed).
pub(crate) fn same_task_read(read: &Task, current: &Task) -> bool {
    if read == current {
        return true;
    }
    read.status == "concluida"
        && current.status == "concluida"
        && *current
            == Task {
                completed_at: current.completed_at.clone(),
                ..read.clone()
            }
}

/// When the only difference between what the form read and the task saved
/// now is a category or the project of the task that no longer exists
/// (deleted meanwhile, which takes it out of every task): what was deleted,
/// as the conflict sentence starts.
fn links_gone(store: &Store, read: &Task, current: &Task) -> Option<&'static str> {
    let categories = store.known_categories_of(&read.categories).ok()?;
    let project = store.known_project_of(&read.project_uid).ok()?;
    let categories_gone = categories != read.categories;
    let project_gone = project != read.project_uid;
    if !categories_gone && !project_gone {
        return None;
    }
    let many = read.categories.len() > categories.len() + 1;
    let without = Task {
        categories,
        project_uid: project,
        ..read.clone()
    };
    if !same_task_read(&without, current) {
        return None;
    }
    Some(match (categories_gone, project_gone, many) {
        (true, true, _) => "Categorias e o projeto desta tarefa foram apagados",
        (true, false, false) => "Uma categoria desta tarefa foi apagada",
        (true, false, true) => "Categorias desta tarefa foram apagadas",
        _ => "O projeto desta tarefa foi apagado",
    })
}

/// `task` (the form's) on top of the task saved now, when what the form
/// read is the same as it (see [`same_task_read`]): the moment of the
/// conclusion the person did not touch is the one saved now.
fn with_stamp_of(mut task: Task, read: Option<&Task>, current: &Task) -> Task {
    let untouched = read.is_some_and(|read| read.completed_at == task.completed_at);
    if untouched && task.status == "concluida" && current.status == "concluida" {
        task.completed_at = current.completed_at.clone();
    }
    task
}

/// A save refused because the record has another version now.
fn is_edit_conflict(error: &anyhow::Error) -> bool {
    crate::intranet::is_edit_conflict(error)
}

/// The name of a field of the task, as the form calls it.
fn field_label(key: &str) -> &'static str {
    match key {
        "title" => "Título",
        "action" => "Ação",
        "status" => "Situação",
        "priority" => "Prioridade",
        "due_date" => "Prazo",
        "due_source" => "Origem do prazo",
        "scheduled_start" | "scheduled_end" => "Planejamento",
        "estimate_minutes" => "Estimativa",
        "reminder_offsets_minutes" => "Avisos",
        "reminder_date" => "Lembrete",
        "parent_task_id" => "Tarefa pai",
        "notes" => "Observações",
        "completed_at" => "Conclusão",
        "dependencies" => "Dependências",
        "checklist" => "Checklist",
        "outcome" => "Resultado",
        "assignee" => "Responsável",
        "categories" => "Categorias",
        "project_uid" => "Projeto",
        "document_id" => "Documento",
        _ => "outros dados",
    }
}

fn fields_of(task: &Task) -> serde_json::Map<String, serde_json::Value> {
    match serde_json::to_value(task) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => serde_json::Map::new(),
    }
}

/// Adds `label` to `list` once.
fn push_label(list: &mut Vec<&'static str>, label: &'static str) {
    if !list.contains(&label) {
        list.push(label);
    }
}

/// The fields in which `b` differs from `a`.
fn changed_fields(a: &Task, b: &Task) -> Vec<&'static str> {
    let (a, b) = (fields_of(a), fields_of(b));
    let mut out = Vec::new();
    for key in a.keys().chain(b.keys()) {
        if a.get(key) != b.get(key) {
            push_label(&mut out, field_label(key));
        }
    }
    out
}

/// The three-way merge of the form: from `base` (what the form read),
/// every field the person did not change takes the value saved there now;
/// a field the person changed keeps the person's value. Gives the merged
/// task and the fields both sides changed to different values (there the
/// person's value was kept and the other one must be shown). `None` when
/// the merged task cannot be read back (it is then not offered).
fn merge_three(base: &Task, theirs: &Task, mine: &Task) -> Option<(Task, Vec<&'static str>)> {
    let (b, t, m) = (fields_of(base), fields_of(theirs), fields_of(mine));
    let mut merged = serde_json::Map::new();
    let mut both = Vec::new();
    let keys: BTreeSet<&String> = b.keys().chain(t.keys()).chain(m.keys()).collect();
    for key in keys {
        let (bv, tv, mv) = (b.get(key), t.get(key), m.get(key));
        let chosen = if mv == bv {
            tv
        } else {
            if tv != bv && tv != mv {
                push_label(&mut both, field_label(key));
            }
            mv
        };
        if let Some(value) = chosen {
            merged.insert(key.clone(), value.clone());
        }
    }
    let task: Task = serde_json::from_value(serde_json::Value::Object(merged)).ok()?;
    Some((task, both))
}

use crate::edit_check::saved_by;

impl TaskPanel {
    /// The person asked to manage the categories (Ajustes, Categorias).
    pub fn take_open_categories(&mut self) -> bool {
        std::mem::take(&mut self.open_categories)
    }
    pub fn take_trash_request(&mut self) -> Option<crate::trash::Target> {
        self.trash_requested
            .take()
            .or_else(|| self.attachments.take_trash_request())
    }
    /// What the person tried to do while the current edit was unsaved.
    pub fn take_blocked(&mut self) -> Option<Intent> {
        self.blocked.take()
    }
    /// Document to show in the read-only consultation window.
    pub fn take_consult_request(&mut self) -> Option<i64> {
        self.consult_requested.take()
    }
    /// What the person asked about the uses of resources in the form
    /// ("Abrir" a use, "Reservar recurso…"), for the app to serve.
    pub fn take_use_request(&mut self) -> Option<crate::resources_ui::UseRequest> {
        self.use_request.take()
    }
    /// Title of the unsaved task, for the "leave the edit?" question.
    pub fn editing_title(&self) -> Option<String> {
        if !self.dirty() {
            return None;
        }
        let draft = self.draft.as_ref()?;
        let title = draft.title.trim();
        Some(if title.is_empty() {
            if draft.id > 0 {
                format!("tarefa #{}", draft.id)
            } else {
                "nova tarefa (sem título)".to_owned()
            }
        } else {
            title.to_owned()
        })
    }
    /// Saves the task being edited. On failure the reason is returned and
    /// also shown in the panel; the edit stays as it was.
    ///
    /// Before anything is written, the task saved now is compared with
    /// what the form read (a refusal as "Conflito de edição simultânea" is
    /// looked at the same way): when it is exactly what the form read, only
    /// its version moved (nothing of anyone would be lost) and the save goes
    /// through on the current version, whatever the number the form holds.
    /// Otherwise the task really changed elsewhere, even when the version
    /// number is the one the form holds: nothing is written, the
    /// person's typing stays in the form, and the version found is kept in
    /// [`Self::edit_conflict`] for the person to join it with theirs
    /// ([`Self::merge_conflict`]) or to keep it ([`Self::take_theirs`]).
    pub fn save_draft(&mut self, store: &mut Store) -> Result<(), String> {
        let Some(task) = self.draft.clone() else {
            return Ok(());
        };
        if self.conflict.is_some() {
            // The base is not what is saved now: saving on it again could
            // only fail, or win over the other version unseen.
            let text = self.conflict_text();
            self.notice(text.clone(), true);
            return Err(text);
        }
        // The version alone never proves that nobody else changed the task
        // (two computers that saved it the same number of times reach the
        // same number with different contents): what is saved now is
        // compared with what the form read before anything is written.
        let mut task = task;
        let mut expected = self.base_version;
        if task.id > 0 && self.original.is_some() {
            match self.look_at_conflict(store, task.id) {
                // Unchanged: saved on the version it has now.
                Some(Ok((version, current))) => {
                    expected = Some(version);
                    task = with_stamp_of(task, self.original.as_ref(), &current);
                }
                Some(Err(conflict)) => {
                    self.conflict = Some(conflict);
                    let text = self.conflict_text();
                    self.notice(text.clone(), true);
                    return Err(text);
                }
                None => {}
            }
        }
        let mut saved = self.save_on(store, &task, expected);
        if let Err(error) = &saved {
            if is_edit_conflict(error) && task.id > 0 {
                match self.look_at_conflict(store, task.id) {
                    // Only the version moved: saved on the current one.
                    Some(Ok((version, current))) => {
                        task = with_stamp_of(task, self.original.as_ref(), &current);
                        saved = self.save_on(store, &task, Some(version))
                    }
                    Some(Err(conflict)) => {
                        self.conflict = Some(conflict);
                        let text = self.conflict_text();
                        self.notice(text.clone(), true);
                        return Err(text);
                    }
                    None => {}
                }
            }
        }
        match saved {
            Ok(id) => {
                self.conflict = None;
                self.removed_step = None;
                self.draft = store
                    .list_tasks()
                    .ok()
                    .and_then(|tasks| tasks.into_iter().find(|t| t.id == id));
                self.original = self.draft.clone();
                self.base_version = store.item_version("task", id).ok().map(|v| v.version);
                // Another change: the last batch can no longer be undone.
                self.batch_undo = None;
                let mut text = "Tarefa salva.".to_owned();
                for note in store.take_cascade_notes() {
                    text.push_str(" • ");
                    text.push_str(&note);
                }
                self.notice(text, false);
                Ok(())
            }
            Err(e) => {
                let text = format!("Não foi possível salvar a tarefa: {e}");
                self.notice(text.clone(), true);
                Err(text)
            }
        }
    }

    fn save_on(
        &self,
        store: &mut Store,
        task: &Task,
        expected: Option<i64>,
    ) -> anyhow::Result<i64> {
        // Taking the task off its project in the form is a removal made on
        // purpose: it must travel even if the stored copy meanwhile lost the link.
        let took_project_off = task.project_uid.is_empty()
            && self
                .original
                .as_ref()
                .is_some_and(|o| !o.project_uid.is_empty());
        if took_project_off {
            store.save_task_clearing_project(task, expected)
        } else {
            store.save_task_checked(task, expected)
        }
    }

    /// After a save refused as a simultaneous edit: `Ok(version)` when the
    /// task saved now is the one the form read (only the version moved),
    /// `Err` with what changed there otherwise; `None` when the task can no
    /// longer be read (deleted, say): the refusal is then said as it came.
    fn look_at_conflict(
        &self,
        store: &Store,
        id: i64,
    ) -> Option<Result<(i64, Task), EditConflict>> {
        let current = store.list_tasks().ok()?.into_iter().find(|t| t.id == id)?;
        let meta = store.item_version("task", id).ok()?;
        if self
            .original
            .as_ref()
            .is_some_and(|read| same_task_read(read, &current))
        {
            return Some(Ok((meta.version, current)));
        }
        let changed_there = self
            .original
            .as_ref()
            .map(|o| changed_fields(o, &current))
            .unwrap_or_default();
        let gone = self
            .original
            .as_ref()
            .and_then(|read| links_gone(store, read, &current));
        Some(Err(EditConflict {
            current,
            version: meta.version,
            changed_there,
            by: saved_by(&meta, &store.active_actor()),
            gone,
        }))
    }

    /// The line the panel shows (tests only).
    #[cfg(test)]
    pub(crate) fn message_for_test(&self) -> &str {
        &self.message
    }

    /// The task changed elsewhere while the form had it open.
    pub fn edit_conflict(&self) -> Option<&EditConflict> {
        self.conflict.as_ref()
    }

    /// The sentence that says the conflict and the ways out.
    pub fn conflict_text(&self) -> String {
        let Some(conflict) = &self.conflict else {
            return String::new();
        };
        if let Some(gone) = conflict.gone {
            return format!(
                "{gone} depois que você abriu a tarefa. Nada foi gravado e o que você digitou continua na ficha. Use “Juntar as duas versões” para tirar da ficha o que foi apagado e revisar antes de salvar, ou “Ficar com a versão de lá” para descartar as suas alterações."
            );
        }
        let what = if conflict.changed_there.is_empty() {
            String::new()
        } else {
            format!(" Mudou lá: {}.", conflict.changed_there.join(", "))
        };
        format!(
            "Esta tarefa foi alterada {} depois que você a abriu (versão #{}).{what} Nada foi gravado e o que você digitou continua na ficha. Use “Juntar as duas versões” para trazer o que mudou lá e revisar antes de salvar, ou “Ficar com a versão de lá” para descartar as suas alterações.",
            conflict.by, conflict.version
        )
    }

    /// "Juntar as duas versões": the form takes what changed there in the
    /// fields the person did not touch and keeps the person's value in the
    /// others; it now stands on the current version and stays unsaved, so
    /// the person reviews it before saving. A field both sides changed is
    /// named, with the value it had there.
    pub fn merge_conflict(&mut self) -> bool {
        let Some(conflict) = self.conflict.clone() else {
            return false;
        };
        let (Some(base), Some(mine)) = (self.original.clone(), self.draft.clone()) else {
            return false;
        };
        let Some((merged, both)) = merge_three(&base, &conflict.current, &mine) else {
            self.notice(
                "Não foi possível juntar as duas versões. Use “Ficar com a versão de lá” e digite de novo o que mudou.",
                true,
            );
            return false;
        };
        self.draft = Some(merged);
        self.original = Some(conflict.current.clone());
        self.base_version = Some(conflict.version);
        self.conflict = None;
        let mut text =
            "As alterações de lá foram trazidas para a ficha, junto com as suas. Revise e salve."
                .to_owned();
        if !both.is_empty() {
            let theirs = fields_of(&conflict.current);
            let mut shown = Vec::new();
            for label in &both {
                let values: Vec<String> = theirs
                    .iter()
                    .filter(|(key, _)| field_label(key) == *label)
                    .map(|(_, value)| match value {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    })
                    .collect();
                shown.push(format!("{label} (lá estava “{}”)", values.join(" – ")));
            }
            text.push_str(&format!(
                " Mudou nos dois lados e ficou o seu: {}.",
                shown.join("; ")
            ));
        }
        self.notice(text, false);
        true
    }

    /// "Ficar com a versão de lá": the person's changes are dropped and the
    /// form shows the task as it is saved now.
    pub fn take_theirs(&mut self) -> bool {
        let Some(conflict) = self.conflict.take() else {
            return false;
        };
        self.removed_step = None;
        self.draft = Some(conflict.current.clone());
        self.original = Some(conflict.current);
        self.base_version = Some(conflict.version);
        self.notice("A ficha mostra a tarefa como está salva agora.", false);
        true
    }

    /// Drops the unsaved changes: an existing task goes back to what is
    /// saved, a new one disappears. After a conflict, what is saved is the
    /// version found there, never the one the form read before it.
    pub fn discard_draft(&mut self) {
        if self.take_theirs() {
            return;
        }
        self.removed_step = None;
        self.draft = self.original.clone();
        self.message.clear();
        if self.draft.is_none() {
            self.base_version = None;
            self.conflict = None;
            self.attachments.forget();
        }
    }
    /// PDF attachment to open in the Ponte reader: (attachment id, label).
    pub fn take_attachment_pdf_request(&mut self) -> Option<(i64, String)> {
        self.attachments.take_pdf_request()
    }
    /// True while an attachment description of the open task is not saved.
    pub fn attachments_dirty(&self) -> bool {
        self.attachments.dirty()
    }
    pub fn document_dirty(&self, id: i64) -> bool {
        self.dirty()
            && self
                .draft
                .as_ref()
                .is_some_and(|task| task.document_id == Some(id))
    }
    pub fn task_dirty(&self, id: i64) -> bool {
        self.dirty() && self.draft.as_ref().is_some_and(|task| task.id == id)
    }
    pub fn forget_task(&mut self, id: i64) {
        if self.draft.as_ref().is_some_and(|task| task.id == id) {
            self.draft = None;
            self.original = None;
            self.base_version = None;
            self.conflict = None;
            self.message.clear();
            self.attachments.forget();
        }
    }

    /// Narrows the list to one document (asked for by the person, e.g. the
    /// ficha's "Ver todas").
    pub fn focus_document(&mut self, id: i64) {
        self.document_filter = Some(id);
        self.query.clear();
        self.apply_nav(NavTarget {
            task: None,
            reset_view: true,
        });
    }
    /// Shows the tasks of every document again.
    pub fn clear_document_filter(&mut self) {
        self.document_filter = None;
    }
    /// Document the list is narrowed to, if any.
    pub fn document_filter(&self) -> Option<i64> {
        self.document_filter
    }
    /// Keeps a document filter only when it already covers this document, so
    /// the task about to open stays in the list.
    fn keep_filter_for(&mut self, task: &Task) {
        self.query.clear();
        self.apply_nav(NavTarget {
            task: Some(task.clone()),
            reset_view: true,
        });
    }

    /// The program, not the person, changes the view or the filters. A
    /// filter that would hide the task shown goes off (the chips show it,
    /// and it stays off for the session); the others stay as they are. None
    /// of this is the person's choice, so none of it is written. Before the
    /// preferences are read it is remembered, to be applied over them.
    fn apply_nav(&mut self, nav: NavTarget) {
        if self.prefs_loaded {
            // What the person changed so far is theirs, not the program's.
            self.sync_choice();
            self.lift_state(&nav);
            self.prefs_seen = self.prefs_now();
        } else {
            self.lift_state(&nav);
            self.nav_pending.push(nav);
        }
    }

    fn lift_state(&mut self, nav: &NavTarget) {
        if nav.reset_view {
            self.view = 0;
        }
        if let Some(task) = &nav.task {
            let mut filters = crate::task_filters::Filters {
                document: self.document_filter,
                categories: std::mem::take(&mut self.category_filter),
                project: std::mem::take(&mut self.project_filter),
                attrs: std::mem::take(&mut self.attrs),
            };
            crate::task_filters::lift_hiding(&mut filters, task);
            self.document_filter = filters.document;
            self.category_filter = filters.categories;
            self.project_filter = filters.project;
            self.attrs = filters.attrs;
        }
    }

    /// Shows the task without hiding it: lifts the filters that would.
    fn reveal(&mut self, task: &Task) {
        self.apply_nav(NavTarget {
            task: Some(task.clone()),
            reset_view: false,
        });
    }
    /// Opens a blank task for this document (`None`: a task without document),
    /// unless another edit is pending.
    pub fn start_new(&mut self, document_id: Option<i64>) -> bool {
        self.begin_new(Task::blank(document_id))
    }

    fn begin_new(&mut self, task: Task) -> bool {
        if self.dirty() {
            return false;
        }
        self.end_selection();
        self.keep_filter_for(&task);
        self.removed_step = None;
        self.draft = Some(task);
        self.original = None;
        self.base_version = None;
        self.conflict = None;
        self.message.clear();
        self.focus_title = true;
        true
    }
    /// Opens a blank task without document with this title and deadline
    /// (`AAAA-MM-DD`, or empty for none), unless another edit is pending.
    /// Nothing is saved: the form holds unsaved work until "Salvar".
    pub fn start_new_captured(&mut self, title: &str, due_date: &str) -> bool {
        if !self.start_new(None) {
            return false;
        }
        if let Some(task) = self.draft.as_mut() {
            task.title = title.to_owned();
            task.due_date = due_date.to_owned();
        }
        true
    }
    /// Opens a blank task for this project (without document), unless
    /// another edit is pending.
    pub fn start_new_in_project(&mut self, project_uid: &str) -> bool {
        let mut task = Task::blank(None);
        task.project_uid = project_uid.to_owned();
        // The filters that would hide it go off, so it can be found after
        // it is saved; a project filter on this very project stays.
        self.begin_new(task)
    }
    pub fn focus_task(&mut self, task: &Task) -> bool {
        if self.dirty() {
            let same = self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.id == task.id && draft.document_id == task.document_id);
            if same {
                self.keep_filter_for(task);
            }
            return same;
        }
        self.end_selection();
        self.keep_filter_for(task);
        self.removed_step = None;
        self.draft = Some(task.clone());
        self.original = Some(task.clone());
        self.base_version = None;
        self.conflict = None;
        self.focus_title = true;
        true
    }
    /// Esc: closes the task panel when nothing would be lost. True when it
    /// did something or when the panel is open but cannot be closed now.
    pub fn key_escape(&mut self) -> bool {
        if self.draft.is_none() {
            // Selection mode: Esc first closes the confirmation, then leaves.
            if self.batch_ask.take().is_some() {
                return true;
            }
            if self.selecting {
                self.end_selection();
                return true;
            }
            return false;
        }
        if !self.dirty() && !self.attachments.dirty() {
            self.close_form();
        } else {
            self.notice(
                "Há alterações não salvas. Salve ou cancele para fechar.",
                false,
            );
        }
        true
    }
    /// Ctrl+S: what "Salvar" does, when it is available. True when a save
    /// was attempted.
    pub fn key_save(&mut self, store: &mut Store) -> bool {
        let Some(task) = &self.draft else {
            return false;
        };
        if !(self.dirty() || task.id == 0) {
            return false;
        }
        let _ = self.save_draft(store);
        true
    }
    /// Ctrl+F: the search box takes the keyboard focus at the next frame.
    pub fn key_find(&mut self) {
        self.focus_search = true;
    }
    /// Ctrl+N: what "Nova tarefa" does: a task for the document the list is
    /// narrowed to (the band says which), otherwise without document. The
    /// document last opened in Documentos is not on this screen, so it does
    /// not decide; the form offers "Escolher documento…".
    pub fn key_new(&mut self, _selected_document: Option<i64>) {
        let target = self.document_filter;
        if !self.start_new(target) {
            self.blocked = Some(Intent::New(target));
        }
    }
    /// The task as it was before the last conclusion (returned once), so the
    /// app can offer "Desfazer".
    pub fn take_concluded(&mut self) -> Option<Task> {
        self.concluded.take()
    }
    /// Reopens a task just concluded, the way "Reabrir" does.
    pub fn undo_conclude(&mut self, store: &mut Store, task_id: i64) -> Result<(), String> {
        self.apply_status_change(store, task_id, false)
    }
    /// The project of the task in the form (tests).
    #[cfg(test)]
    pub fn draft_project_uid(&self) -> Option<&str> {
        self.draft.as_ref().map(|t| t.project_uid.as_str())
    }
    /// Types a title in the form (tests).
    #[cfg(test)]
    pub fn set_draft_title(&mut self, title: &str) {
        if let Some(task) = self.draft.as_mut() {
            task.title = title.to_owned();
        }
    }
    /// The task in the panel; a new, unsaved one has no id.
    pub fn open_task_id(&self) -> Option<i64> {
        self.draft.as_ref().map(|t| t.id).filter(|id| *id > 0)
    }

    /// Opens a task of the list (a click on a row, or on a task of the chain
    /// of dependencies): the view, the search and the filters stay as they
    /// are, except a filter that would hide a task that is not in the list.
    /// Refused (false) while a different task has unsaved changes. A task
    /// that comes from outside the list is opened with
    /// [`Self::open_task_from_elsewhere`].
    pub fn open_task(&mut self, task: &Task, store: &Store) -> bool {
        self.open_task_with(task, store, false)
    }

    /// Opens a task that comes from another area (a document, Hoje, a
    /// project, the search, an atendimento): what would hide it goes off,
    /// the search text and the view included (the view goes back to "Todas",
    /// as for `focus_task`).
    pub fn open_task_from_elsewhere(&mut self, task: &Task, store: &Store) -> bool {
        self.open_task_with(task, store, true)
    }

    fn open_task_with(&mut self, task: &Task, store: &Store, elsewhere: bool) -> bool {
        let show = |panel: &mut Self| {
            if elsewhere {
                panel.keep_filter_for(task);
            } else {
                panel.reveal(task);
            }
        };
        if self.draft.as_ref().is_some_and(|t| t.id == task.id) {
            show(self);
            return true;
        }
        if self.dirty() {
            return false;
        }
        self.end_selection();
        show(self);
        self.original = Some(task.clone());
        self.draft = Some(task.clone());
        self.base_version = store.item_version("task", task.id).ok().map(|v| v.version);
        self.conflict = None;
        self.message.clear();
        self.focus_title = true;
        true
    }

    pub fn forget_document(&mut self, id: i64) {
        if self.document_filter == Some(id) {
            self.document_filter = None;
        }
        if self
            .draft
            .as_ref()
            .is_some_and(|t| t.document_id == Some(id))
        {
            self.draft = None;
            self.original = None;
            self.base_version = None;
            self.conflict = None;
            self.message.clear();
        }
    }
    pub fn prepare_suggestion(
        &mut self,
        document_id: i64,
        suggestion: &crate::model::ActionSuggestion,
        priority: &str,
    ) -> bool {
        if self.dirty() {
            return false;
        }
        let mut task = Task::new(document_id);
        task.title = format!("{} — revisar providência", suggestion.action);
        task.action = suggestion.action.clone();
        task.priority = priority.into();
        task.notes = format!(
            "{SUGGESTION_NOTE_MARKER}\nMotivo: {}\nBase informada: {}",
            suggestion.reason, suggestion.evidence
        );
        self.open_prepared(task);
        true
    }

    /// Opens the form with the task a proposal of an analysis describes
    /// (`task_from_proposal`): nothing is saved, the form is unsaved work
    /// until "Salvar". False while another task is being edited.
    pub fn prepare_proposal(&mut self, document_id: i64, proposal: &TaskProposal) -> bool {
        if self.dirty() {
            return false;
        }
        self.open_prepared(task_from_proposal(document_id, proposal));
        true
    }

    /// The form on a task made by the program: filters and version as
    /// `start_new` leaves them.
    fn open_prepared(&mut self, task: Task) {
        self.end_selection();
        self.keep_filter_for(&task);
        self.draft = Some(task);
        self.original = None;
        self.base_version = None;
        self.conflict = None;
        self.focus_title = true;
        self.notice(
            "Revise e salve para criar a tarefa. Nada foi enviado ao SIGADOC.",
            false,
        );
    }
    /// True while the form holds something that would be lost. A new task
    /// nobody has touched yet (still exactly what "Nova tarefa" proposes)
    /// has nothing to lose and does not count.
    pub fn dirty(&self) -> bool {
        match (&self.draft, &self.original) {
            (Some(draft), None) => !is_untouched_blank(draft),
            (draft, original) => draft != original,
        }
    }

    fn notice(&mut self, text: impl Into<String>, error: bool) {
        self.message = text.into();
        self.message_is_error = error;
    }

    /// True when the panel may enter selection mode: nothing unsaved is
    /// open and no request is waiting for the app's question about it.
    fn can_select(&self) -> bool {
        !self.dirty() && !self.attachments.dirty() && self.blocked.is_none()
    }

    /// "Selecionar": closes a task form nobody has changed and turns the
    /// selection mode on. Refused (false) while something would be lost.
    fn start_selection(&mut self) -> bool {
        if !self.can_select() {
            return false;
        }
        if self.draft.is_some() {
            self.close_form();
        }
        self.selecting = true;
        self.selected.clear();
        self.reset_batch_inputs();
        true
    }

    /// Leaves selection mode: the selection and any open confirmation go.
    /// The result line of the last batch stays.
    fn end_selection(&mut self) {
        self.selecting = false;
        self.selected.clear();
        self.reset_batch_inputs();
    }

    /// Closes the confirmation of the action bar and forgets what was typed.
    fn reset_batch_inputs(&mut self) {
        self.batch_ask = None;
        self.batch_due.clear();
        self.batch_due_clear = false;
        self.batch_assignee.clear();
        self.batch_assignee_clear = false;
        self.batch_priority.clear();
        self.batch_category.clear();
    }

    /// Adds or takes out one task; a change of the selection closes the
    /// confirmation, which counted the previous one.
    fn toggle_selected(&mut self, id: i64) {
        if !self.selected.remove(&id) {
            self.selected.insert(id);
        }
        self.reset_batch_inputs();
    }

    fn select_all(&mut self, visible: &[i64]) {
        self.selected = visible.iter().copied().collect();
        self.reset_batch_inputs();
    }

    /// True once after a batch or its undo changed tasks, so the app can
    /// refresh what it shows elsewhere (counts on the rail, the ficha).
    pub fn take_batch_changed(&mut self) -> bool {
        std::mem::take(&mut self.batch_changed)
    }

    /// The app says each frame whether a background job runs; deleting
    /// waits for it, as the single delete does.
    pub fn set_busy(&mut self, busy: bool) {
        self.busy = busy;
    }

    /// Applies the confirmed change to the tasks of the snapshot. Afterwards
    /// the selection keeps only the tasks that were left as they were.
    fn run_batch(&mut self, store: &mut Store, snapshot: &batch::Snapshot, change: batch::Change) {
        if self.busy && change == batch::Change::Trash {
            // The confirmation stays open until the job is over.
            self.batch_ask = Some(Ask {
                kind: AskKind::Trash,
                snapshot: snapshot.clone(),
            });
            return;
        }
        self.reset_batch_inputs();
        if self.dirty() {
            self.batch_result = Some((
                "Salve ou cancele as alterações da tarefa aberta antes de continuar.".to_owned(),
                Tone::Danger,
            ));
            return;
        }
        let outcome = batch::apply_batch(store, snapshot, &change);
        self.selected = outcome.skipped.iter().map(|s| s.id).collect();
        let tone = if outcome.done == 0 {
            Tone::Danger
        } else if outcome.skipped.is_empty() {
            Tone::Ok
        } else {
            Tone::Warn
        };
        self.batch_result = Some((batch::message(Some(&change), false, &outcome), tone));
        for item in &outcome.undo {
            if item.touched == batch::Touched::Untrash {
                self.forget_task(item.id);
            }
        }
        self.batch_changed |= outcome.done > 0;
        self.batch_undo = (!outcome.undo.is_empty()).then(|| BatchUndo {
            at: std::time::Instant::now(),
            items: outcome.undo,
            trash: change == batch::Change::Trash,
        });
    }

    /// "Desfazer" on the result line: puts back what the last batch changed.
    fn run_undo(&mut self, store: &mut Store) {
        let Some(undo) = self.batch_undo.as_ref() else {
            return;
        };
        if undo.at.elapsed().as_secs() >= batch::UNDO_SECONDS {
            self.batch_undo = None;
            return;
        }
        if self.dirty() || self.attachments.dirty() {
            // The undo stays (its time keeps running): nothing is lost silently.
            self.notice("Salve ou cancele a tarefa aberta antes de desfazer.", true);
            return;
        }
        let Some(undo) = self.batch_undo.take() else {
            return;
        };
        let outcome = batch::undo_batch(store, &undo.items);
        let tone = if outcome.done == 0 {
            Tone::Danger
        } else if outcome.skipped.is_empty() {
            Tone::Ok
        } else {
            Tone::Warn
        };
        self.batch_result = Some((batch::message(None, undo.trash, &outcome), tone));
        self.batch_changed |= outcome.done > 0;
    }

    /// The strip under the filters in selection mode: how many are chosen
    /// and the ways to change that.
    fn selection_band(&mut self, ui: &mut egui::Ui, visible: &[i64]) {
        let count = self.selected.len();
        egui::Frame::new()
            .fill(c().sunken)
            .corner_radius(egui::CornerRadius::same(theme::RADIUS))
            .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S3;
                    ui.label(
                        RichText::new(if count == 0 {
                            "Nenhuma selecionada".to_owned()
                        } else {
                            crate::labels::count(count, "selecionada", "selecionadas")
                        })
                        .font(theme::font_strong(theme::SIZE_BODY)),
                    );
                    if ui
                        .add_enabled(
                            !visible.is_empty() && count < visible.len(),
                            widgets::quiet("Selecionar todas as visíveis"),
                        )
                        .on_hover_text("Seleciona as tarefas que estão na lista agora (Ctrl+A).")
                        .clicked()
                    {
                        self.select_all(visible);
                    }
                    if ui
                        .add_enabled(count > 0, widgets::quiet("Limpar seleção"))
                        .clicked()
                    {
                        self.selected.clear();
                        self.reset_batch_inputs();
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add(widgets::secondary("Sair da seleção"))
                            .on_hover_text("Volta à lista de sempre (Esc).")
                            .clicked()
                        {
                            self.end_selection();
                        }
                    });
                });
            });
    }

    /// The bar at the bottom: the result line of the last batch and, while
    /// something is selected, the actions or the confirmation of one.
    fn show_batch_bar(
        &mut self,
        ui: &mut egui::Ui,
        actor: &str,
        categories: &[Category],
        present: &[String],
    ) -> Option<BarAction> {
        let mut action = None;
        let count_text = |n: usize| crate::labels::count(n, "tarefa", "tarefas");
        egui::Panel::bottom("task-batch")
            .resizable(false)
            .frame(egui::Frame::new())
            .show(ui, |ui| {
                ui.add_space(S2);
                ui.spacing_mut().item_spacing.y = S2;
                if let Some((text, tone)) = self.batch_result.clone() {
                    let (fg, bg) = tone.colors();
                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let can_undo = self.batch_undo.is_some();
                                let reserved = 40.0 + if can_undo { 100.0 } else { 0.0 };
                                let width = (ui.available_width() - reserved).max(100.0);
                                ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                                    ui.set_width(width);
                                    ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
                                });
                                if can_undo
                                    && ui
                                        .add(widgets::secondary(format!("{} Desfazer", icon::UNDO)))
                                        .on_hover_text("Volta estas tarefas ao que eram, se não tiverem sido alteradas depois. Vale por 30 segundos.")
                                        .clicked()
                                {
                                    action = Some(BarAction::Undo);
                                }
                                if widgets::icon_button(ui, icon::CLOSE, "Fechar").clicked() {
                                    action = Some(BarAction::CloseResult);
                                }
                            });
                        });
                }
                if !(self.selecting && !self.selected.is_empty()) {
                    return;
                }
                widgets::card_frame()
                    .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing = egui::vec2(S2, S2);
                        let Some(kind) = self.batch_ask.as_ref().map(|a| a.kind) else {
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .add(widgets::primary(format!("{} Concluir", icon::CHECK)))
                                    .on_hover_text("Conclui as tarefas selecionadas. Nada é enviado ao SIGADOC.")
                                    .clicked()
                                {
                                    action = Some(BarAction::Ask(AskKind::Conclude));
                                }
                                for (label, kind, hint) in [
                                    ("Prazo…", AskKind::Due, "Muda o prazo de todas as selecionadas."),
                                    ("Responsável…", AskKind::Assignee, "Muda o responsável de todas as selecionadas."),
                                    ("Prioridade…", AskKind::Priority, "Muda a prioridade de todas as selecionadas."),
                                    ("Adicionar categoria…", AskKind::AddCategory, "Põe uma categoria em todas as selecionadas."),
                                    ("Remover categoria…", AskKind::RemoveCategory, "Tira uma categoria de todas as selecionadas."),
                                ] {
                                    if ui
                                        .add(widgets::secondary(label))
                                        .on_hover_text(hint)
                                        .clicked()
                                    {
                                        action = Some(BarAction::Ask(kind));
                                    }
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui
                                            .add_enabled(!self.busy, widgets::danger(format!("{} Excluir…", icon::TRASH)))
                                            .on_hover_text("Manda as tarefas selecionadas para a Lixeira, de onde podem ser restauradas.")
                                            .on_disabled_hover_text("Aguarde a operação em andamento.")
                                            .clicked()
                                        {
                                            action = Some(BarAction::Ask(AskKind::Trash));
                                        }
                                    },
                                );
                            });
                            return;
                        };
                        let n = self.batch_ask.as_ref().map_or(0, |a| a.snapshot.len());
                        let tasks_text = count_text(n);
                        // The sentence of the confirmation, the change it
                        // stands for (None while the choice is incomplete) and
                        // the name of its button.
                        let (sentence, change, button): (String, Option<batch::Change>, &str) =
                            match kind {
                                AskKind::Conclude => (
                                    format!("Concluir {tasks_text}?"),
                                    Some(batch::Change::Conclude),
                                    "Concluir",
                                ),
                                AskKind::Trash => (
                                    format!(
                                        "Excluir {tasks_text}? {} para a Lixeira.",
                                        if n == 1 { "Ela vai" } else { "Elas vão" }
                                    ),
                                    Some(batch::Change::Trash),
                                    "Excluir",
                                ),
                                AskKind::Due => {
                                    ui.horizontal_wrapped(|ui| {
                                        let before = self.batch_due.clone();
                                        crate::labels::date_field(ui, "batch-due", &mut self.batch_due);
                                        if self.batch_due != before {
                                            self.batch_due_clear = false;
                                        }
                                        if widgets::chip(ui, self.batch_due_clear, "Sem prazo").clicked() {
                                            self.batch_due_clear = !self.batch_due_clear;
                                            if self.batch_due_clear {
                                                self.batch_due.clear();
                                            }
                                        }
                                    });
                                    let typed = crate::labels::parse_typed_date_on(
                                        &self.batch_due,
                                        chrono::Local::now().date_naive(),
                                    );
                                    match (self.batch_due_clear, typed) {
                                        (true, _) => (
                                            format!("Tirar o prazo de {tasks_text}?"),
                                            Some(batch::Change::Due(String::new())),
                                            "Tirar prazo",
                                        ),
                                        (false, Some(iso)) => (
                                            format!(
                                                "Mudar o prazo de {tasks_text} para {}?",
                                                crate::labels::date(&iso)
                                            ),
                                            Some(batch::Change::Due(iso)),
                                            "Mudar prazo",
                                        ),
                                        (false, None) => (
                                            format!("Escolha o novo prazo de {tasks_text}."),
                                            None,
                                            "Mudar prazo",
                                        ),
                                    }
                                }
                                AskKind::Assignee => {
                                    ui.horizontal_wrapped(|ui| {
                                        let before = self.batch_assignee.clone();
                                        ui.add(
                                            egui::TextEdit::singleline(&mut self.batch_assignee)
                                                .hint_text("Nome do responsável")
                                                .desired_width(220.0),
                                        );
                                        if self.batch_assignee != before {
                                            self.batch_assignee_clear = false;
                                        }
                                        if ui
                                            .add(widgets::secondary("Eu"))
                                            .on_hover_text(format!("Atribuir a {actor}"))
                                            .clicked()
                                        {
                                            self.batch_assignee = actor.to_owned();
                                            self.batch_assignee_clear = false;
                                        }
                                        if widgets::chip(ui, self.batch_assignee_clear, "Sem responsável").clicked() {
                                            self.batch_assignee_clear = !self.batch_assignee_clear;
                                            if self.batch_assignee_clear {
                                                self.batch_assignee.clear();
                                            }
                                        }
                                    });
                                    let name = self.batch_assignee.trim().to_owned();
                                    let valid = name.len() <= 256 && !name.chars().any(char::is_control);
                                    if self.batch_assignee_clear {
                                        (
                                            format!("Deixar {tasks_text} sem responsável?"),
                                            Some(batch::Change::Assignee(String::new())),
                                            "Tirar responsável",
                                        )
                                    } else if name.is_empty() {
                                        (
                                            format!("Digite o responsável de {tasks_text}."),
                                            None,
                                            "Atribuir",
                                        )
                                    } else if !valid {
                                        (
                                            "O nome do responsável é longo demais ou tem caracteres inválidos.".to_owned(),
                                            None,
                                            "Atribuir",
                                        )
                                    } else {
                                        (
                                            format!("Atribuir {tasks_text} a {name}?"),
                                            Some(batch::Change::Assignee(name)),
                                            "Atribuir",
                                        )
                                    }
                                }
                                AskKind::AddCategory | AskKind::RemoveCategory => {
                                    let adding = kind == AskKind::AddCategory;
                                    let choices: Vec<&Category> = categories
                                        .iter()
                                        .filter(|c| {
                                            if adding {
                                                !c.archived
                                            } else {
                                                present.contains(&c.uid)
                                            }
                                        })
                                        .collect();
                                    ui.horizontal_wrapped(|ui| {
                                        for category in &choices {
                                            let on = self.batch_category == category.uid;
                                            if widgets::chip(ui, on, &category.name).clicked() {
                                                self.batch_category = category.uid.clone();
                                            }
                                        }
                                    });
                                    let chosen = choices
                                        .iter()
                                        .find(|c| c.uid == self.batch_category)
                                        .map(|c| (c.uid.clone(), c.name.clone()));
                                    let button = if adding { "Adicionar" } else { "Remover" };
                                    match chosen {
                                        Some((uid, name)) if adding => (
                                            format!("Adicionar a categoria «{name}» a {tasks_text}?"),
                                            Some(batch::Change::AddCategory(uid, name)),
                                            button,
                                        ),
                                        Some((uid, name)) => (
                                            format!("Tirar a categoria «{name}» de {tasks_text}?"),
                                            Some(batch::Change::RemoveCategory(uid, name)),
                                            button,
                                        ),
                                        None if choices.is_empty() && adding => (
                                            "Não há categorias para adicionar. Crie uma em Ajustes ▸ Categorias.".to_owned(),
                                            None,
                                            button,
                                        ),
                                        None if choices.is_empty() => (
                                            "As tarefas selecionadas não têm categorias.".to_owned(),
                                            None,
                                            button,
                                        ),
                                        None => (
                                            format!("Escolha a categoria para {tasks_text}."),
                                            None,
                                            button,
                                        ),
                                    }
                                }
                                AskKind::Priority => {
                                    ui.horizontal_wrapped(|ui| {
                                        for choice in batch::PRIORITIES {
                                            if widgets::chip(
                                                ui,
                                                self.batch_priority == choice,
                                                crate::labels::priority(choice),
                                            )
                                            .clicked()
                                            {
                                                self.batch_priority = choice.to_owned();
                                            }
                                        }
                                    });
                                    if self.batch_priority.is_empty() {
                                        (
                                            format!("Escolha a nova prioridade de {tasks_text}."),
                                            None,
                                            "Mudar prioridade",
                                        )
                                    } else {
                                        (
                                            format!(
                                                "Mudar a prioridade de {tasks_text} para {}?",
                                                crate::labels::priority(&self.batch_priority)
                                            ),
                                            Some(batch::Change::Priority(self.batch_priority.clone())),
                                            "Mudar prioridade",
                                        )
                                    }
                                }
                            };
                        ui.horizontal_wrapped(|ui| {
                            ui.label(
                                RichText::new(sentence).font(theme::font_strong(theme::SIZE_BODY)),
                            );
                            let ready = change.is_some();
                            let confirm = if kind == AskKind::Trash {
                                widgets::danger(button)
                            } else if kind == AskKind::Conclude {
                                widgets::primary(button)
                            } else {
                                widgets::secondary(button)
                            };
                            let waits = self.busy && kind == AskKind::Trash;
                            if ui
                                .add_enabled(ready && !waits, confirm)
                                .on_disabled_hover_text(if waits {
                                    "Aguarde a operação em andamento."
                                } else {
                                    "Complete a escolha para continuar."
                                })
                                .clicked()
                            {
                                if let Some(change) = change {
                                    action = Some(BarAction::Apply(change));
                                }
                            }
                            if ui.add(widgets::quiet("Cancelar")).clicked() {
                                action = Some(BarAction::Cancel);
                            }
                        });
                        if kind == AskKind::Conclude {
                            widgets::small_muted(
                                ui,
                                "As que já estão concluídas ou esperam outra tarefa em aberto ficam como estão, e o resultado diz quais.",
                            );
                        }
                    });
            });
        action
    }

    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        selected_document: Option<i64>,
    ) -> Option<i64> {
        let mut open = None;
        self.restore_prefs(store);
        self.ensure_view(store);
        self.save_prefs();
        if let Some(error) = self.load_error.clone() {
            let (fg, bg) = Tone::Danger.colors();
            egui::Frame::new()
                .fill(bg)
                .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                .outer_margin(egui::Margin::same(S4 as i8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(error).color(fg));
                    });
                });
            return None;
        }
        // "Desfazer" of the last batch is offered for a short while only.
        if let Some(undo) = &self.batch_undo {
            let left = std::time::Duration::from_secs(batch::UNDO_SECONDS)
                .saturating_sub(undo.at.elapsed());
            if left.is_zero() {
                self.batch_undo = None;
            } else {
                ui.ctx().request_repaint_after(left);
            }
        }
        let actor = store.active_actor();
        let categories = store.list_categories_active().unwrap_or_default();
        let projects = store.list_projects_active().unwrap_or_default();
        let projects_in_trash =
            crate::trash::trashed_uids(&store.conn, crate::trash::Kind::Project)
                .unwrap_or_default();
        let data = std::mem::take(&mut self.data);
        let tasks = &data.tasks;
        let assignees = crate::task_filters::assignee_names(tasks, true);
        let everyone = crate::task_filters::assignee_names(tasks, false);
        let documents = &data.documents;
        let index: DocumentIndex = documents.iter().map(|d| (d.id, d)).collect();
        let number_of = |id: i64| {
            index
                .get(&id)
                .map(|d| d.document_number.as_str())
                .unwrap_or("documento não disponível")
        };
        let today = chrono::Local::now().date_naive();
        let today_text = today.format("%Y-%m-%d").to_string();
        let deps = crate::tasks::Dependencies::new(tasks);
        // The chip counts and the listed tasks come from the view kept for
        // this library and these controls (see `ensure_view`).
        let derived = self.derived.take().unwrap_or_default();
        let [all_count, today_count, week_count, overdue_count] = derived.counts;
        let visible: Vec<&Task> = derived.visible.iter().map(|&i| &tasks[i]).collect();
        self.derived = Some(derived);

        // Only what can be seen can stay selected, so no action ever reaches
        // a task the person cannot see.
        let visible_ids: Vec<i64> = visible.iter().map(|t| t.id).collect();
        if self.selecting {
            if batch::retain_visible(&mut self.selected, &visible_ids) {
                self.batch_ask = None;
            }
            // Ctrl+A, unless a text box has the keyboard.
            if !ui.ctx().egui_wants_keyboard_input()
                && ui.input_mut(|i| {
                    i.consume_shortcut(&egui::KeyboardShortcut::new(
                        egui::Modifiers::COMMAND,
                        egui::Key::A,
                    ))
                })
            {
                self.select_all(&visible_ids);
            }
        } else if !self.selected.is_empty() {
            self.selected.clear();
        }
        let mut bar_action: Option<BarAction> = None;

        let mut out = RowOut::default();

        // The task form is the side panel on the right; the rest is the area.
        if self.draft.is_some() {
            // In a narrow window the form gives up some width so the list keeps room.
            let form_width = FORM_WIDTH.min((ui.available_width() * 0.55).max(FORM_MIN_WIDTH));
            egui::Panel::right("task-form")
                .exact_size(form_width)
                .resizable(false)
                .frame(egui::Frame::new().fill(c().surface))
                .show(ui, |ui| {
                    if let Some(id) = self.show_form(ui, store, tasks, documents) {
                        open = Some(id);
                    }
                });
        }

        // Fields the person chose on purpose in the empty state of the list.
        let mut chosen: Vec<crate::task_filters::Field> = Vec::new();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(S4 as i8, S3 as i8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = S2;
                // With the task form open in a small window the area is narrow:
                // the search and the list controls take rows of their own, so
                // nothing is pushed out of sight.
                let narrow = ui.available_width() < NARROW_AREA;
                // Area header: name, search and the one primary action.
                ui.horizontal(|ui| {
                    widgets::heading(ui, "Tarefas");
                    crate::help_ui::help(ui,
                        "Cada documento importado recebe uma tarefa de triagem. Também é possível criar tarefas sem documento (tarefas avulsas) e vinculá-las a um documento depois. As tarefas são locais: concluir aqui não tramita nem assina nada no SIGADOC.",
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // With the list narrowed to a document the task is
                        // for it; otherwise it belongs to no document.
                        let target = self.document_filter;
                        let new_task = ui.add(widgets::primary(format!("{} Nova tarefa", icon::PLUS)));
                        let new_task = match target {
                            Some(id) => new_task.on_hover_text(format!("Cria uma tarefa para {}", number_of(id))),
                            None => new_task.on_hover_text("Cria uma tarefa sem documento (tarefa avulsa). Ela pode ser vinculada a um documento depois."),
                        };
                        if new_task.clicked() && !self.start_new(target) {
                            self.blocked = Some(Intent::New(target));
                        }
                        if !narrow {
                            let search = widgets::search(
                                ui,
                                &mut self.query,
                                "Buscar tarefa ou documento",
                                280.0,
                            );
                            if std::mem::take(&mut self.focus_search) {
                                search.request_focus();
                            }
                        }
                        if !self.selecting
                            && ui
                                .add_enabled(self.can_select(), widgets::quiet("Selecionar"))
                                .on_hover_text("Escolhe várias tarefas para concluir, mudar o prazo, o responsável ou a prioridade, ou excluir de uma vez.")
                                .on_disabled_hover_text("Salve ou cancele as alterações da tarefa aberta antes de selecionar.")
                                .clicked()
                        {
                            self.start_selection();
                        }
                    });
                });
                if narrow {
                    let width = (ui.available_width() - 48.0).max(120.0);
                    let search =
                        widgets::search(ui, &mut self.query, "Buscar tarefa ou documento", width);
                    if std::mem::take(&mut self.focus_search) {
                        search.request_focus();
                    }
                }
                // Second row: the views as chips, and the checkbox on the right.
                let checkbox_width = if narrow { 0.0 } else { 330.0 };
                let sort_controls = |ui: &mut egui::Ui, show_done: &mut bool, sort: &mut usize| {
                    ui.add_space(S1);
                    ui.checkbox(show_done, "Mostrar concluídas");
                    egui::ComboBox::from_id_salt("task-sort")
                        .selected_text(format!("Ordenar: {}", SORTS[(*sort).min(SORTS.len() - 1)]))
                        .show_ui(ui, |ui| {
                            for (index, name) in SORTS.iter().enumerate() {
                                ui.selectable_value(sort, index, *name);
                            }
                        })
                        .response
                        .on_hover_text(
                            "Ordem das tarefas dentro de cada grupo. “Mais recentes”: as registradas por último no acervo primeiro; as recebidas pela sincronização podem seguir a ordem do acervo de onde vieram.",
                        );
                };
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        egui::vec2((ui.available_width() - checkbox_width).max(200.0), 0.0),
                        egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                        |ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(S2, S2);
                            for index in PRIMARY_VIEWS {
                                let label = match index {
                                    0 => format!("{} · {all_count}", VIEWS[index]),
                                    2 => format!("{} · {today_count}", VIEWS[index]),
                                    3 => format!("{} · {week_count}", VIEWS[index]),
                                    _ => format!("{} · {overdue_count}", VIEWS[index]),
                                };
                                if widgets::chip(ui, self.view == index, label).clicked() {
                                    self.choose_view(index);
                                }
                            }
                            let in_more = SECONDARY_VIEWS.contains(&self.view);
                            let more_label = if in_more {
                                format!("{} {}", VIEWS[self.view], icon::DOWN)
                            } else {
                                format!("Mais {}", icon::DOWN)
                            };
                            let more = widgets::chip(ui, in_more, more_label);
                            egui::Popup::menu(&more).show(|ui| {
                                for index in SECONDARY_VIEWS {
                                    if ui.selectable_label(self.view == index, VIEWS[index]).clicked() {
                                        self.choose_view(index);
                                    }
                                }
                            });
                            ui.checkbox(&mut self.unplanned_only, "Ainda não planejadas");
                            if (!categories.is_empty() || self.category_filter.is_active())
                                && crate::category_ui::category_filter_button(
                                    ui,
                                    "tasks",
                                    &mut self.category_filter,
                                    &categories,
                                )
                            {
                                self.chose(&[crate::task_filters::Field::Categories]);
                            }
                            if (!projects.is_empty() || self.project_filter.is_active())
                                && crate::project_ui::project_filter_button(
                                    ui,
                                    "tasks",
                                    &mut self.project_filter,
                                    &projects,
                                )
                            {
                                self.chose(&[crate::task_filters::Field::Project]);
                            }
                            if let Some(me) = crate::task_filters::own_name(&actor, &everyone) {
                                let on = self.attrs.is_mine(me);
                                if widgets::chip(ui, on, "Minhas tarefas")
                                    .on_hover_text(format!(
                                        "Mostra só as tarefas em que o responsável é {me}."
                                    ))
                                    .clicked()
                                {
                                    self.attrs.set_mine(me, !on);
                                    self.chose(&[crate::task_filters::Field::Assignee]);
                                }
                            }
                            self.attr_chips(ui, &assignees);
                            let filtered = self.category_filter.is_active()
                                || self.project_filter.is_active()
                                || self.attrs.is_active();
                            if filtered
                                && ui
                                    .add(widgets::quiet("Limpar filtros"))
                                    .on_hover_text("Tira os filtros de categoria, projeto, responsável, prioridade e situação.")
                                    .clicked()
                            {
                                self.clear_filters();
                            }
                            // A discreet way to narrow the list to the document
                            // open in Documentos.
                            if let (None, Some(id)) = (self.document_filter, selected_document) {
                                if ui
                                    .add(widgets::quiet(format!("Só as de {}", number_of(id))))
                                    .on_hover_text("Mostra só as tarefas do documento aberto em Documentos.")
                                    .clicked()
                                {
                                    self.document_filter = Some(id);
                                }
                            }
                        },
                    );
                    if !narrow {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            sort_controls(ui, &mut self.show_done, &mut self.sort);
                        });
                    }
                });
                if narrow {
                    ui.horizontal(|ui| sort_controls(ui, &mut self.show_done, &mut self.sort));
                }
                if self.selecting {
                    self.selection_band(ui, &visible_ids);
                }
                // Band that says the list is narrowed to one document.
                if let Some(id) = self.document_filter {
                    let title = index.get(&id).map(|d| d.title.as_str()).unwrap_or("");
                    let text = if title.is_empty() {
                        format!("Mostrando só as tarefas de {}", number_of(id))
                    } else {
                        format!("Mostrando só as tarefas de {} — {title}", number_of(id))
                    };
                    egui::Frame::new()
                        .fill(c().primary_soft)
                        .stroke(egui::Stroke::new(1.0, c().primary))
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.add(widgets::quiet("Ver todas")).clicked() {
                                            self.document_filter = None;
                                        }
                                        ui.with_layout(
                                            egui::Layout::left_to_right(egui::Align::Center),
                                            |ui| {
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(text)
                                                            .font(theme::font_strong(theme::SIZE_BODY))
                                                            .color(c().text),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                    },
                                );
                            });
                        });
                }
                if !self.message.is_empty() {
                    let (fg, bg) = if self.message_is_error { Tone::Danger } else { Tone::Ok }.colors();
                    let text = self.message.clone();
                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let width = (ui.available_width() - 40.0).max(100.0);
                                ui.allocate_ui(egui::vec2(width, 0.0), |ui| {
                                    ui.set_width(width);
                                    ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
                                });
                                if widgets::icon_button(ui, icon::CLOSE, "Fechar").clicked() {
                                    self.message.clear();
                                }
                            });
                        });
                }

                // The action bar and the result of the last batch sit at the
                // bottom, under the list.
                if (self.selecting && !self.selected.is_empty()) || self.batch_result.is_some() {
                    // Categories on the selected tasks: what "Remover categoria" offers.
                    let present: Vec<String> = tasks
                        .iter()
                        .filter(|t| self.selected.contains(&t.id))
                        .flat_map(|t| t.categories.iter().cloned())
                        .collect();
                    bar_action = self.show_batch_bar(ui, &actor, &categories, &present);
                }

                // The list: tasks grouped by deadline, one card per group.
                let focus =self.draft.as_ref().map(|t| t.id).filter(|id| *id > 0);
                let focus_before: Vec<i64> = focus
                    .map(|id| deps.direct(id).iter().map(|t| t.id).collect())
                    .unwrap_or_default();
                let focus_after: Vec<i64> = focus
                    .map(|id| {
                        tasks
                            .iter()
                            .filter(|t| t.dependencies.contains(&id))
                            .map(|t| t.id)
                            .collect()
                    })
                    .unwrap_or_default();
                let env = ListEnv {
                    tasks,
                    documents,
                    deps: &deps,
                    attachment_counts: &data.attachment_counts,
                    focus_before: &focus_before,
                    focus_after: &focus_after,
                    today: &today_text,
                    editing: self.draft.as_ref().map(|t| t.id),
                    editing_dirty: self.dirty(),
                    selecting: self.selecting,
                    selected: &self.selected,
                    categories: &categories,
                    projects: &projects,
                    projects_in_trash: &projects_in_trash,
                };
                let mut groups: [Vec<&Task>; 5] = Default::default();
                for task in &visible {
                    let slot = match task.bucket(&today_text) {
                        crate::tasks::Bucket::Late => 0,
                        crate::tasks::Bucket::Today => 1,
                        crate::tasks::Bucket::Upcoming => 2,
                        crate::tasks::Bucket::NoDeadline => 3,
                        crate::tasks::Bucket::Done => 4,
                    };
                    groups[slot].push(task);
                }
                let titles_of_groups = [
                    ("Atrasadas", Some(c().danger)),
                    ("Para hoje", None),
                    ("Próximas", None),
                    ("Sem prazo", None),
                    ("Concluídas", None),
                ];
                // A view that already is one deadline group needs no overline.
                let single_group = matches!(self.view, 2 | 4 | 7);
                #[allow(unused_mut)]
                let mut list_scroll = egui::ScrollArea::vertical()
                    .id_salt("task-manager")
                    .auto_shrink([false, false]);
                #[cfg(feature = "shots")]
                if crate::shots::active() {
                    list_scroll = list_scroll.vertical_scroll_offset(self.shots_scroll);
                }
                list_scroll.show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 0.0;
                        if visible.is_empty() {
                            let text = if self.attrs.is_active() && !tasks.is_empty() {
                                format!(
                                    "Nenhuma tarefa com o filtro escolhido ({}) nesta visão.",
                                    self.attrs.describe()
                                )
                            } else if self.project_filter.is_active() && !tasks.is_empty() {
                                "Nenhuma tarefa deste filtro de projeto nesta visão.".to_owned()
                            } else if self.category_filter.is_active() && !tasks.is_empty() {
                                "Nenhuma tarefa com as categorias escolhidas nesta visão.".to_owned()
                            } else {
                                empty_text(
                                    &self.query,
                                    self.document_filter.is_some(),
                                    tasks.is_empty(),
                                    self.view,
                                    self.show_done,
                                )
                            };
                            ui.add_space(S4 * 2.0);
                            ui.vertical_centered(|ui| {
                                ui.spacing_mut().item_spacing.y = S2;
                                widgets::muted(ui, text);
                                if !self.query.trim().is_empty() {
                                    if ui.add(widgets::quiet("Limpar a busca")).clicked() {
                                        self.query.clear();
                                    }
                                    if self.attrs.is_active()
                                        && !tasks.is_empty()
                                        && ui.add(widgets::quiet("Limpar filtros")).clicked()
                                    {
                                        self.category_filter.clear();
                                        self.project_filter = ProjectFilter::Any;
                                        self.attrs.clear();
                                        chosen.extend(FILTER_FIELDS);
                                    }
                                } else if self.attrs.is_active() && !tasks.is_empty() {
                                    if ui.add(widgets::quiet("Limpar filtros")).clicked() {
                                        self.category_filter.clear();
                                        self.project_filter = ProjectFilter::Any;
                                        self.attrs.clear();
                                        chosen.extend(FILTER_FIELDS);
                                    }
                                } else if self.project_filter.is_active() && !tasks.is_empty() {
                                    if ui.add(widgets::quiet("Limpar o filtro de projeto")).clicked() {
                                        self.project_filter = ProjectFilter::Any;
                                        chosen.push(crate::task_filters::Field::Project);
                                    }
                                } else if self.category_filter.is_active() && !tasks.is_empty() {
                                    if ui.add(widgets::quiet("Limpar as categorias")).clicked() {
                                        self.category_filter.clear();
                                        chosen.push(crate::task_filters::Field::Categories);
                                    }
                                } else {
                                    ui.horizontal(|ui| {
                                        // Centred pair of ways out of an empty list.
                                        let both = self.document_filter.is_some()
                                            && !self.show_done
                                            && !tasks.is_empty();
                                        let width = if both { 250.0 } else { 150.0 };
                                        ui.add_space(((ui.available_width() - width) / 2.0).max(0.0));
                                        if self.document_filter.is_some()
                                            && ui.add(widgets::quiet("Ver todas")).clicked()
                                        {
                                            self.document_filter = None;
                                        }
                                        if !self.show_done
                                            && !tasks.is_empty()
                                            && ui
                                                .add(widgets::quiet("Mostrar concluídas"))
                                                .on_hover_text("Inclui na lista as tarefas já concluídas.")
                                                .clicked()
                                        {
                                            self.show_done = true;
                                        }
                                    });
                                }
                            });
                        }
                        for (index, group) in groups.iter().enumerate() {
                            if group.is_empty() {
                                continue;
                            }
                            if !single_group {
                                ui.add_space(S3);
                                let (name, color) = titles_of_groups[index];
                                widgets::overline(ui, name, color);
                                ui.add_space(S1);
                            } else {
                                ui.add_space(S2);
                            }
                            widgets::card_frame()
                                .inner_margin(egui::Margin::ZERO)
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.spacing_mut().item_spacing.y = 0.0;
                                    for (position, task) in group.iter().enumerate() {
                                        // A task hangs from the one it waits
                                        // for only when that one is above it
                                        // in this same group.
                                        // Only the default order keeps them together.
                                        let nested = self.sort == 0
                                            && group[..position]
                                                .iter()
                                                .any(|above| task.dependencies.contains(&above.id));
                                        // Controls keep the task's own id, so a
                                        // click never lands on a neighbour when
                                        // the list changes under the pointer.
                                        ui.push_id(("task", task.id), |ui| {
                                            task_row(
                                                ui,
                                                &env,
                                                task,
                                                position == 0,
                                                position + 1 == group.len(),
                                                nested,
                                                &mut out,
                                            );
                                        });
                                    }
                                });
                        }
                        ui.add_space(S4);
                    });
            });

        self.chose(&chosen);
        if let Some(task) = out.select.or_else(|| self.open_task_requested.take()) {
            if !self.open_task(&task, store) {
                self.blocked = Some(Intent::Open(task));
            }
        }
        if let Some(id) = out.complete {
            let _ = self.apply_status_change(store, id, true);
        }
        if let Some(id) = out.reopen {
            let _ = self.apply_status_change(store, id, false);
        }
        if let Some(id) = out.toggle {
            self.toggle_selected(id);
        }
        if let Some(action) = bar_action {
            match action {
                BarAction::Ask(kind) => {
                    self.reset_batch_inputs();
                    let snapshot = batch::snapshot(store, &self.selected, tasks);
                    self.batch_ask = Some(Ask { kind, snapshot });
                }
                BarAction::Cancel => self.reset_batch_inputs(),
                BarAction::Apply(change) => {
                    if let Some(ask) = self.batch_ask.take() {
                        self.run_batch(store, &ask.snapshot, change);
                    }
                }
                BarAction::Undo => self.run_undo(store),
                BarAction::CloseResult => {
                    self.batch_result = None;
                    self.batch_undo = None;
                }
            }
            ui.ctx().request_repaint();
        }
        self.data = data;
        open
    }

    /// Reads the library again only when it changed since the data in hand
    /// was read: a save on this connection (this screen's or another's), a
    /// synchronization or the team server (`Store::library_stamp`). A failed
    /// read is tried again at the next frame.
    fn reload_if_changed(&mut self, store: &Store) {
        let stamp = store.library_stamp();
        if stamp.is_none()
            || stamp != self.loaded_stamp
            || self.load_error.is_some()
            || self.loaded_stamp.is_none()
        {
            self.reload(store);
        }
    }

    /// First frame: brings back the view and the filters kept on this
    /// computer, dropping silently what no longer exists. Waits for a frame
    /// in which the library could be read.
    fn restore_prefs(&mut self, store: &Store) {
        if !self.prefs_loaded {
            self.restore_from(store, crate::task_filters::load());
        }
    }

    /// [`Self::restore_prefs`] with the preferences given. A task opened
    /// from another area before this ran keeps the view and filters it asked
    /// for, and nothing is written for it.
    fn restore_from(&mut self, store: &Store, saved: Option<crate::task_filters::Saved>) {
        if self.prefs_loaded {
            return;
        }
        self.reload_if_changed(store);
        if self.load_error.is_some() {
            return;
        }
        self.prefs_loaded = true;
        let moved = std::mem::take(&mut self.nav_pending);
        let Some(saved) = saved else {
            self.prefs_saved = Some(crate::task_filters::Saved::default());
            self.prefs_choice = crate::task_filters::Saved::default();
            for nav in &moved {
                self.lift_state(nav);
            }
            self.prefs_seen = self.prefs_now();
            return;
        };
        let categories = store.list_categories_active().unwrap_or_default();
        let projects = store.list_projects_active().unwrap_or_default();
        let category_uids: Vec<&str> = categories.iter().map(|c| c.uid.as_str()).collect();
        let project_uids: Vec<&str> = projects.iter().map(|p| p.uid.as_str()).collect();
        let names = crate::task_filters::assignee_names(&self.data.tasks, false);
        let restored = saved.restore(VIEWS.len(), &category_uids, &project_uids, &names);
        self.view = restored.view;
        self.category_filter = restored.categories;
        self.project_filter = restored.project;
        self.attrs = restored.attrs;
        // What the person chose is what was read; what the program did
        // before (a task shown from elsewhere) is applied over all of it.
        self.prefs_saved = Some(saved);
        self.prefs_choice = self.prefs_now();
        for nav in &moved {
            self.lift_state(nav);
        }
        self.prefs_seen = self.prefs_now();
    }

    /// Brings the person's choice up to date with what they changed since
    /// the last time: only the fields they touched.
    fn sync_choice(&mut self) {
        let now = self.prefs_now();
        self.prefs_choice = self.prefs_choice.with_changes(&self.prefs_seen, &now);
        self.prefs_seen = now;
    }

    fn prefs_now(&self) -> crate::task_filters::Saved {
        crate::task_filters::Saved::of(
            self.view,
            &self.category_filter,
            &self.project_filter,
            &self.attrs,
        )
    }

    /// The preferences to write now: the person's choice, when it differs
    /// from what the file holds. What the program changed is never in it.
    fn prefs_to_save(&mut self) -> Option<crate::task_filters::Saved> {
        if !self.prefs_loaded {
            return None;
        }
        self.sync_choice();
        let choice = self.prefs_choice.clone();
        if !crate::task_filters::needs_saving(self.prefs_saved.as_ref(), &choice) {
            return None;
        }
        self.prefs_saved = Some(choice.clone());
        Some(choice)
    }

    /// Keeps the view and the filters on this computer when they changed.
    fn save_prefs(&mut self) {
        if let Some(now) = self.prefs_to_save() {
            crate::task_filters::save(&now);
        }
    }

    /// Takes off the filters of category, project, responsável, prioridade
    /// and situação (not the view, the search or the document).
    fn clear_filters(&mut self) {
        self.category_filter.clear();
        self.project_filter = ProjectFilter::Any;
        self.attrs.clear();
        self.chose(&FILTER_FIELDS);
    }

    /// The person chose these fields on purpose: their choice is recorded
    /// as it is on screen now, even when that is what was there already
    /// (a filter the program had lifted, chosen "off" again, must not come
    /// back at the next start).
    fn chose(&mut self, fields: &[crate::task_filters::Field]) {
        if !self.prefs_loaded || fields.is_empty() {
            return;
        }
        // What else the person changed so far is theirs too.
        self.sync_choice();
        let now = self.prefs_now();
        for field in fields {
            self.prefs_choice.copy_field(&now, *field);
        }
    }

    /// The person picked a view.
    fn choose_view(&mut self, index: usize) {
        self.view = index;
        self.chose(&[crate::task_filters::Field::View]);
    }

    /// The chips of responsável, prioridade and situação.
    fn attr_chips(&mut self, ui: &mut egui::Ui, assignees: &[String]) {
        use crate::task_filters::{AssigneeFilter, PRIORITIES, STATUSES};
        let current = match &self.attrs.assignee {
            AssigneeFilter::Any => None,
            AssigneeFilter::Without => Some("sem responsável".to_owned()),
            AssigneeFilter::Named(name) => Some(name.clone()),
        };
        let mut options = vec![
            ("Todos os responsáveis".to_owned(), current.is_none()),
            (
                "Sem responsável".to_owned(),
                self.attrs.assignee == AssigneeFilter::Without,
            ),
        ];
        for name in assignees {
            options.push((name.clone(), self.attrs.is_mine(name)));
        }
        // A name nobody has any more is still shown, so it can be seen and left.
        if let AssigneeFilter::Named(name) = &self.attrs.assignee {
            if !assignees.iter().any(|n| self.attrs.is_mine(n)) {
                options.push((name.clone(), true));
            }
        }
        if let Some(index) = choice_chip(
            ui,
            "assignee",
            "Responsável",
            "Mostra só as tarefas de um responsável, ou as que não têm.",
            current.as_deref(),
            &options,
        ) {
            self.attrs.assignee = match index {
                0 => AssigneeFilter::Any,
                1 => AssigneeFilter::Without,
                n => AssigneeFilter::Named(options[n].0.clone()),
            };
            self.chose(&[crate::task_filters::Field::Assignee]);
        }

        let options: Vec<(String, bool)> = std::iter::once((
            "Todas as prioridades".to_owned(),
            self.attrs.priority.is_none(),
        ))
        .chain(PRIORITIES.iter().map(|p| {
            (
                crate::tasks::priority_label(p).to_owned(),
                self.attrs.priority.as_deref() == Some(*p),
            )
        }))
        .collect();
        let shown = self
            .attrs
            .priority
            .as_deref()
            .map(|p| crate::tasks::priority_label(p).to_owned());
        if let Some(index) = choice_chip(
            ui,
            "priority",
            "Prioridade",
            "Mostra só as tarefas de uma prioridade.",
            shown.as_deref(),
            &options,
        ) {
            self.attrs.priority = index.checked_sub(1).map(|i| PRIORITIES[i].to_owned());
            self.chose(&[crate::task_filters::Field::Priority]);
        }

        let options: Vec<(String, bool)> =
            std::iter::once(("Todas as situações".to_owned(), self.attrs.status.is_none()))
                .chain(STATUSES.iter().map(|s| {
                    (
                        crate::tasks::status_label(s).to_owned(),
                        self.attrs.status.as_deref() == Some(*s),
                    )
                }))
                .collect();
        let shown = self
            .attrs
            .status
            .as_deref()
            .map(|s| crate::tasks::status_label(s).to_owned());
        if let Some(index) = choice_chip(
            ui,
            "status",
            "Situação",
            "Mostra só as tarefas pendentes, em análise ou aguardando.",
            shown.as_deref(),
            &options,
        ) {
            self.attrs.status = index.checked_sub(1).map(|i| STATUSES[i].to_owned());
            self.chose(&[crate::task_filters::Field::Status]);
        }
    }

    /// Brings the loaded data and the view derived from it up to date for
    /// this frame: the chip counts and the tasks listed, in order. The view is
    /// rebuilt only when the library (as read), the controls or the day
    /// changed; the lowercase text each task is searched in is built once
    /// per load, when someone first searches.
    fn ensure_view(&mut self, store: &Store) {
        self.reload_if_changed(store);
        if self.load_error.is_some() {
            return;
        }
        let today = chrono::Local::now().date_naive();
        let key = ViewKey {
            stamp: self.loaded_stamp,
            view: self.view,
            query: self.query.trim().to_lowercase(),
            show_done: self.show_done,
            document: self.document_filter,
            categories: self.category_filter.clone(),
            project: self.project_filter.clone(),
            attrs: self.attrs.clone(),
            unplanned_only: self.unplanned_only,
            sort: self.sort,
            today: today.format("%Y-%m-%d").to_string(),
        };
        if key.stamp.is_some() && self.derived.as_ref().is_some_and(|d| d.key == key) {
            return;
        }
        self.derived = Some(self.derive(key, today));
    }

    fn derive(&mut self, key: ViewKey, today: chrono::NaiveDate) -> Derived {
        if !key.query.is_empty() && self.data.haystacks.is_none() {
            let index: DocumentIndex = self.data.documents.iter().map(|d| (d.id, d)).collect();
            let haystacks = self
                .data
                .tasks
                .iter()
                .map(|task| {
                    let id = task.document_id;
                    search_haystack(
                        task,
                        id.and_then(|id| index.get(&id).copied()),
                        id.and_then(|id| self.data.contexts.get(&id)),
                    )
                })
                .collect();
            self.data.haystacks = Some(haystacks);
        }
        let data = &self.data;
        let tasks = &data.tasks;
        let index: DocumentIndex = data.documents.iter().map(|d| (d.id, d)).collect();
        let deps = crate::tasks::Dependencies::new(tasks);
        let week_text = (today + chrono::Duration::days(7))
            .format("%Y-%m-%d")
            .to_string();
        let scope = Scope {
            document: key.document,
            query: &key.query,
            show_done: key.show_done,
            today: &key.today,
            week: &week_text,
            categories: &key.categories,
            project: &key.project,
            attrs: &key.attrs,
        };
        let haystacks = data.haystacks.as_deref();
        // The chips count what each view would list right now.
        let counts = view_counts_with(
            tasks,
            &index,
            &data.contexts,
            &deps,
            &scope,
            key.unplanned_only,
            haystacks,
        );
        let visible: Vec<&Task> = tasks
            .iter()
            .enumerate()
            .filter(|(position, task)| {
                let context = task.document_id.and_then(|id| data.contexts.get(&id));
                in_scope_with(task, &scope, || {
                    haystack_of(
                        haystacks,
                        *position,
                        task,
                        &index,
                        &data.contexts,
                    )
                }) && in_view(key.view, task, context, &deps, &scope)
                    // "Ainda não planejadas": open tasks without working hours,
                    // the same rule as the list at the end of the Semana view.
                    && (!key.unplanned_only
                        || (!task.is_done() && task.scheduled_start.is_empty()))
            })
            .map(|(_, task)| task)
            .collect();
        // Each task after the ones it depends on; ties keep the usual order.
        // Another sort is applied on top of that, keeping it for ties.
        let visible = sort_tasks(deps.order(&visible), key.sort, &index);
        let position: std::collections::HashMap<i64, usize> = tasks
            .iter()
            .enumerate()
            .map(|(position, task)| (task.id, position))
            .collect();
        let visible = visible.iter().map(|task| position[&task.id]).collect();
        Derived {
            key,
            counts,
            visible,
        }
    }

    /// Reads the library again: tasks, documents, attachment counts and the
    /// work context of each document. A failure is kept to be shown.
    fn reload(&mut self, store: &Store) {
        // Read before the data: a commit while reading shows up as a change
        // at the next frame.
        let stamp = store.library_stamp();
        let read = store.list_tasks().and_then(|tasks| {
            let documents = store.list_documents("")?;
            Ok((tasks, documents))
        });
        match read {
            Ok((tasks, documents)) => {
                let contexts = documents
                    .iter()
                    .filter_map(|d| store.load_work_context(d.id).ok().map(|c| (d.id, c)))
                    .collect();
                let attachment_counts = store.attachment_counts("task");
                // What could not be read is read again at the next frame.
                self.loaded_stamp = attachment_counts.is_ok().then_some(stamp).flatten();
                self.data = Loaded {
                    tasks,
                    documents,
                    attachment_counts: attachment_counts.unwrap_or_default(),
                    contexts,
                    haystacks: None,
                };
                self.load_error = None;
            }
            Err(e) => {
                self.loaded_stamp = None;
                self.load_error = Some(format!("Não foi possível ler as tarefas: {e}"));
            }
        }
    }

    /// Closes the form of a task nobody has changed.
    fn close_form(&mut self) {
        self.removed_step = None;
        self.draft = None;
        self.original = None;
        self.base_version = None;
        self.conflict = None;
        self.message.clear();
        self.attachments.forget();
    }

    fn show_form(
        &mut self,
        ui: &mut egui::Ui,
        store: &mut Store,
        tasks: &[Task],
        documents: &[crate::model::DocumentSummary],
    ) -> Option<i64> {
        let mut open = None;
        if let Some(task) = &self.draft {
            if task.id > 0 && self.base_version.is_none() {
                self.base_version = store.item_version("task", task.id).ok().map(|v| v.version);
            }
        }
        let current_actor = store.active_actor();
        let categories = store.list_categories_active().unwrap_or_default();
        let categories_in_trash = store.list_categories_in_trash().unwrap_or_default();
        let projects = store.list_projects_active().unwrap_or_default();
        let projects_in_trash =
            crate::trash::trashed_uids(&store.conn, crate::trash::Kind::Project)
                .unwrap_or_default();
        let mut category_error: Option<String> = None;
        let mut manage_categories = false;
        let deps = crate::tasks::Dependencies::new(tasks);
        let mut save = false;
        let mut cancel = false;
        let mut conclude = false;
        let mut delete = false;
        let mut close = false;
        let mut merge = false;
        let mut theirs = false;
        let conflict_text = self.conflict.is_some().then(|| self.conflict_text());
        let mut open_task: Option<Task> = None;
        // A new task: the document chosen for it (`Some(None)`: none). A saved
        // one: the document it was asked to move to.
        let mut new_link: Option<Option<i64>> = None;
        let mut relink: Option<Option<i64>> = None;
        let dirty = self.dirty();
        let (task_id, task_status, document_id) = {
            let task = self.draft.as_ref()?;
            (task.id, task.status.clone(), task.document_id)
        };
        let panel_margin = egui::Margin::symmetric(S4 as i8, S3 as i8);

        // Header: name of the panel, the unsaved mark and the close button.
        egui::Frame::new().inner_margin(panel_margin).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if task_id > 0 { "Tarefa" } else { "Nova tarefa" })
                        .font(theme::font_strong(17.0)),
                );
                if dirty {
                    widgets::pill(ui, "Não salva", Tone::Warn);
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let response = ui.add_enabled_ui(!dirty && !self.attachments.dirty(), |ui| {
                        widgets::icon_button(ui, icon::CLOSE, "Fechar o painel")
                    });
                    if response.inner.clicked() {
                        close = true;
                    }
                    response
                        .response
                        .on_disabled_hover_text("Salve ou cancele as alterações antes de fechar.");
                });
            });
            let document = document_id.and_then(|id| documents.iter().find(|d| d.id == id));
            ui.add(
                egui::Label::new(
                    RichText::new(match (document_id, document) {
                        (None, _) => "Sem documento".to_owned(),
                        (Some(_), Some(d)) if !d.title.trim().is_empty() => {
                            format!("Documento: {} — {}", d.document_number, d.title.trim())
                        }
                        (Some(_), Some(d)) => format!("Documento: {}", d.document_number),
                        (Some(_), None) => "Documento: não disponível".to_owned(),
                    })
                    .size(theme::SIZE_SMALL)
                    .color(c().muted),
                )
                .wrap(),
            );
            ui.horizontal_wrapped(|ui| {
                if let Some(document_id) = document_id {
                    if ui
                        .add(widgets::quiet(format!("{} Consultar documento", icon::EYE)))
                        .on_hover_text("Mostra o texto e os PDFs do documento numa janela por cima desta ficha, para copiar um prazo ou conferir um trecho sem sair da tarefa.")
                        .clicked()
                    {
                        self.consult_requested = Some(document_id);
                    }
                    if ui
                        .add(widgets::quiet(format!("{} Ir para o documento", icon::DOCUMENT)))
                        .on_hover_text("Abre a ficha completa do documento. Se a tarefa tiver alterações não salvas, o Ponte pergunta antes o que fazer com elas.")
                        .clicked()
                    {
                        open = Some(document_id);
                    }
                }
                if task_id == 0 {
                    // A new task: choose the document before saving.
                    if document_id.is_some() {
                        if ui
                            .add(widgets::quiet("Sem documento"))
                            .on_hover_text("Cria a tarefa sem ligá-la a um documento (tarefa avulsa). Ela pode ser vinculada a um documento depois.")
                            .clicked()
                        {
                            new_link = Some(None);
                        }
                    } else if ui
                        .add(widgets::quiet("Escolher documento…"))
                        .on_hover_text("Liga a nova tarefa a um documento do acervo.")
                        .clicked()
                    {
                        self.picking = true;
                    }
                } else {
                    // A saved task changes its link only here, never through
                    // the form's Salvar.
                    let free = !dirty && !self.attachments.dirty();
                    let hint = "Salve ou cancele as alterações antes de mudar o documento da tarefa.";
                    let label = if document_id.is_none() {
                        "Vincular a um documento…"
                    } else {
                        "Trocar de documento…"
                    };
                    if ui
                        .add_enabled(free, widgets::quiet(label))
                        .on_hover_text(if document_id.is_none() {
                            "Uma tarefa avulsa não pertence a nenhum documento. Vinculá-la a um documento a leva para a ficha dele; ela continua sendo a mesma tarefa, com anexos e lista de providências."
                        } else {
                            "Leva a tarefa para outro documento. Ela continua sendo a mesma tarefa, com anexos e lista de providências."
                        })
                        .on_disabled_hover_text(hint)
                        .clicked()
                    {
                        self.picking = true;
                        self.confirm_unlink = false;
                    }
                    if document_id.is_some()
                        && ui
                            .add_enabled(free, widgets::quiet("Desvincular do documento"))
                            .on_hover_text("Tira a tarefa do documento: ela fica em Tarefas, sem documento.")
                            .on_disabled_hover_text(hint)
                            .clicked()
                    {
                        self.confirm_unlink = true;
                        self.picking = false;
                    }
                }
            });
            if self.confirm_unlink && document_id.is_some() {
                ui.horizontal_wrapped(|ui| {
                    widgets::small_muted(
                        ui,
                        "A tarefa continua em Tarefas, sem documento. Os anexos e a lista de providências ficam com ela.",
                    );
                    if ui.add(widgets::secondary("Desvincular")).clicked() {
                        relink = Some(None);
                        self.confirm_unlink = false;
                    }
                    if ui.add(widgets::quiet("Cancelar")).clicked() {
                        self.confirm_unlink = false;
                    }
                });
            }
            if self.picking {
                ui.add_space(S1);
                widgets::field_label(ui, "Escolher o documento");
                if let Some(chosen) = self.doc_picker.show(
                    ui,
                    store,
                    "Número ou assunto do documento",
                ) {
                    self.picking = false;
                    if task_id == 0 {
                        new_link = Some(Some(chosen.id));
                    } else {
                        relink = Some(Some(chosen.id));
                    }
                }
                if ui.add(widgets::quiet("Cancelar")).clicked() {
                    self.picking = false;
                    self.doc_picker.clear();
                }
            }
            // Uses of rooms, books and equipment tied to a saved task.
            if task_id > 0 {
                let link = crate::resources_ui::UseLink::Task(task_id);
                let uses = crate::resources_ui::linked_uses(store, &link);
                ui.add_space(S1);
                for item in &uses {
                    ui.horizontal(|ui| {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui
                                .add(widgets::quiet("Abrir"))
                                .on_hover_text("Abre o uso na área Recursos.")
                                .clicked()
                            {
                                self.use_request =
                                    Some(crate::resources_ui::UseRequest::Open(item.uid.clone()));
                            }
                            widgets::pill(ui, item.label.clone(), item.tone);
                            ui.with_layout(
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.add(egui::Label::new(item.text.as_str()).wrap());
                                },
                            );
                        });
                    });
                }
                if ui
                    .add(widgets::quiet(format!(
                        "{} Reservar recurso…",
                        icon::RESOURCES
                    )))
                    .on_hover_text("Reserva ou empresta uma sala, um livro ou um equipamento para esta tarefa.")
                    .clicked()
                {
                    self.use_request = Some(crate::resources_ui::UseRequest::Reserve(link));
                }
            }
        });
        ui.separator();

        // Footer, fixed at the bottom: Salvar, Concluir, Cancelar; Excluir apart.
        egui::Panel::bottom("task-form-foot")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(c().surface)
                    .inner_margin(panel_margin),
            )
            .show(ui, |ui| {
                let top = ui.max_rect();
                ui.painter().hline(
                    (top.left() - S4)..=(top.right() + S4),
                    top.top() - S3,
                    egui::Stroke::new(1.0, c().outline),
                );
                // Changed elsewhere after the form read it: the two ways out,
                // above Salvar (which waits for the choice).
                if let Some(text) = &conflict_text {
                    let (fg, bg) = Tone::Warn.colors();
                    egui::Frame::new()
                        .fill(bg)
                        .corner_radius(egui::CornerRadius::same(theme::RADIUS))
                        .inner_margin(egui::Margin::symmetric(S3 as i8, S2 as i8))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(text).color(fg)).wrap());
                            ui.horizontal(|ui| {
                                merge = ui
                                    .add(widgets::secondary("Juntar as duas versões"))
                                    .on_hover_text("Traz o que mudou lá nos campos que você não mexeu e mantém o que você digitou nos outros. A tarefa fica para você revisar e salvar.")
                                    .clicked();
                                theirs = ui
                                    .add(widgets::quiet("Ficar com a versão de lá"))
                                    .on_hover_text("Descarta as suas alterações e mostra a tarefa como está salva agora.")
                                    .clicked();
                            });
                        });
                    ui.add_space(S2);
                }
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = S2;
                    save = ui
                        .add_enabled(
                            (dirty || task_id == 0) && conflict_text.is_none(),
                            widgets::primary("Salvar"),
                        )
                        .on_disabled_hover_text("Escolha antes o que fazer com a versão de lá.")
                        .clicked();
                    if task_id > 0 && task_status != "concluida" {
                        conclude = ui
                            .add_enabled(!dirty, widgets::secondary("Concluir"))
                            .on_disabled_hover_text(
                                "Salve ou cancele as alterações antes de concluir.",
                            )
                            .clicked();
                    }
                    cancel = ui
                        .add_enabled(dirty || task_id == 0, widgets::quiet("Cancelar"))
                        .clicked();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        delete = ui
                            .add_enabled(task_id > 0 && !dirty, widgets::danger("Excluir…"))
                            .on_disabled_hover_text(
                                "Salve ou cancele as alterações antes de excluir esta tarefa.",
                            )
                            .clicked();
                    });
                });
            });

        let focus_title = std::mem::take(&mut self.focus_title);
        let Some(task) = &mut self.draft else {
            return None;
        };
        #[cfg(feature = "shots")]
        let force_details = self.shots_details;
        #[cfg(feature = "shots")]
        let shots_form_scroll = self.shots_form_scroll;
        #[allow(unused_mut)]
        let mut form_scroll = egui::ScrollArea::vertical()
            .id_salt("task-form")
            .auto_shrink([false, false]);
        #[cfg(feature = "shots")]
        if crate::shots::active() {
            form_scroll = form_scroll.vertical_scroll_offset(shots_form_scroll);
        }
        form_scroll.show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin::symmetric(S4 as i8, S3 as i8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.spacing_mut().item_spacing.y = S1;
                        widgets::field_label(ui, "Título");
                        let title_edit = ui.add(
                            egui::TextEdit::singleline(&mut task.title).desired_width(f32::INFINITY),
                        );
                        if focus_title {
                            title_edit.request_focus();
                        }
                        ui.add_space(S2);
                        two_columns(
                            ui,
                            0.62,
                            |ui| {
                                ui.horizontal(|ui| {
                                    widgets::field_label(ui, "Prazo");
                                    crate::help_ui::help(
                                        ui,
                                        "Deixe vazio se não houver prazo confirmado. Anote logo abaixo de onde veio o prazo.",
                                    );
                                });
                                let response =
                                    crate::labels::date_field(ui, ("task-due", task_id), &mut task.due_date);
                                if !task.due_date.trim().is_empty()
                                    && crate::labels::parse_typed_date_on(
                                        &task.due_date,
                                        chrono::Local::now().date_naive(),
                                    )
                                    .is_none()
                                {
                                    widgets::outline(ui, response.rect.expand(2.0), c().danger);
                                }
                                if !task.due_date.is_empty() || !task.due_source.is_empty() {
                                    widgets::field_label(ui, "De onde veio o prazo (trecho, arquivo ou orientação)");
                                    ui.add(egui::TextEdit::singleline(&mut task.due_source).desired_width(f32::INFINITY));
                                }
                            },
                            |ui| {
                                widgets::field_label(ui, "Prioridade");
                                egui::ComboBox::from_id_salt("Prioridade")
                                    .selected_text(crate::labels::priority(&task.priority).to_owned())
                                    .width(ui.available_width() - 24.0)
                                    .show_ui(ui, |ui| {
                                        for choice in ["baixa", "normal", "alta", "urgente"] {
                                            ui.selectable_value(
                                                &mut task.priority,
                                                choice.to_string(),
                                                crate::labels::priority(choice),
                                            );
                                        }
                                    });
                            },
                        );
                        ui.add_space(S2);
                        ui.horizontal(|ui| {
                            widgets::field_label(ui, "Planejamento (quando você vai trabalhar nela)");
                            crate::help_ui::help(ui, "Não muda o prazo. Hora em branco: 09:00 no início e 18:00 no fim.");
                        });
                        if task.scheduled_start.is_empty() && task.scheduled_end.is_empty() {
                            let cache_id = egui::Id::unique("task-form-projection");
                            let stamp = store.library_stamp();
                            let cached = ui.data(|d| d.get_temp::<FormProjectionCache>(cache_id));
                            let result = cached.filter(|cached| stamp.is_some() && cached.stamp == stamp && cached.task == *task).unwrap_or_else(|| {
                                let mut projection_tasks = tasks.to_vec();
                                if let Some(existing) = projection_tasks.iter_mut().find(|t| t.id == task.id) { *existing = task.clone(); }
                                else { projection_tasks.push(task.clone()); }
                                let projections = crate::projection::project(&projection_tasks);
                                let period = projections.get(&task.id).copied();
                                let title = crate::projection::anchor_title(task, &projection_tasks, &projections).unwrap_or("tarefa anterior").to_owned();
                                let result = FormProjectionCache { stamp, task: task.clone(), period, title };
                                ui.data_mut(|d| d.insert_temp(cache_id, result.clone()));
                                result
                            });
                            if let Some((start, end)) = result.period {
                                let title = &result.title;
                                widgets::small_muted(ui, format!("Previsto: {} – {} (depois de {})", start.format("%d/%m %H:%M"), end.format("%d/%m %H:%M"), title));
                                if ui.add(widgets::quiet("Fixar este período")).clicked() {
                                    task.scheduled_start = start.format("%Y-%m-%dT%H:%M").to_string();
                                    task.scheduled_end = end.format("%Y-%m-%dT%H:%M").to_string();
                                }
                            }
                        }
                        ui.label("Início");
                        let start_changed = crate::labels::datetime_field(ui, ("task-start", &task.uid), &mut task.scheduled_start, "09:00").changed();
                        ui.label("Fim");
                        crate::labels::datetime_field(ui, ("task-end", &task.uid), &mut task.scheduled_end, "18:00");
                        let mut days = task.estimate_minutes.div_ceil(1440);
                        let estimate_changed = ui.horizontal(|ui| {
                            ui.label("Estimativa em dias (0 = sem estimativa)");
                            ui.add(egui::DragValue::new(&mut days).range(0..=365).clamp_existing_to_range(false)).changed()
                        }).inner;
                        if estimate_changed { task.estimate_minutes = days * 1440; }
                        if task.estimate_minutes % 1440 != 0 { widgets::small_muted(ui, format!("Estimativa anterior: {} min", task.estimate_minutes)); }
                        let auto_id = ui.make_persistent_id(("task-auto-end", &task.uid));
                        let last_auto: Option<String> = ui.data(|d| d.get_temp(auto_id));
                        if (start_changed || estimate_changed) && days > 0 && (task.scheduled_end.is_empty() || last_auto.as_ref() == Some(&task.scheduled_end)) {
                            if let Ok(start) = chrono::NaiveDateTime::parse_from_str(&task.scheduled_start, "%Y-%m-%dT%H:%M") {
                                task.scheduled_end = crate::projection::work_end(start, days).format("%Y-%m-%dT%H:%M").to_string();
                                ui.data_mut(|d| d.insert_temp(auto_id, task.scheduled_end.clone()));
                            }
                        }
                        if planned_end_after_due(&task.scheduled_end, &task.due_date) {
                            ui.label(RichText::new(format!("⚠ O fim planejado passa do prazo ({}).", crate::labels::date(&task.due_date))).color(c().warn));
                        }
                        let impact_id = egui::Id::unique("task-form-impact");
                        let stamp = store.library_stamp();
                        let today = chrono::Local::now().date_naive();
                        let cached = ui.data(|d| d.get_temp::<FormImpactCache>(impact_id));
                        let result = cached.filter(|cached| stamp.is_some() && cached.stamp == stamp && cached.task == *task && cached.today == today).unwrap_or_else(|| {
                            let result = FormImpactCache { stamp, task: task.clone(), today, impact: crate::impact::impact(tasks, task, today) };
                            ui.data_mut(|d| d.insert_temp(impact_id, result.clone()));
                            result
                        });
                        let impact = &result.impact;
                        if !impact.is_empty() {
                            ui.add(egui::Label::new(RichText::new("Efeito desta mudança (ainda não salva)").small().strong()).truncate());
                            let period = |value: Option<(chrono::NaiveDateTime, chrono::NaiveDateTime)>| match value {
                                Some((start, end)) => format!("previsto {} – {}", start.format("%d/%m"), end.format("%d/%m")),
                                None => "sem previsão".to_owned(),
                            };
                            for moved in impact.moved.iter().take(4) {
                                ui.add(egui::Label::new(RichText::new(format!("{}: {} → {}", moved.title, period(moved.before), period(moved.after))).small().weak()).wrap());
                            }
                            if impact.moved.len() > 4 { widgets::small_muted(ui, format!("e mais {} tarefas", impact.moved.len() - 4)); }
                            for risk in impact.new_risks.iter().take(3) {
                                ui.add(egui::Label::new(RichText::new(format!("⚠ Entra em risco: {} — {}", risk.title, crate::risk::reason(risk))).small().color(c().warn)).wrap());
                            }
                            if impact.new_risks.len() > 3 { widgets::small_muted(ui, format!("e mais {}", impact.new_risks.len() - 3)); }
                            for risk in impact.cleared_risks.iter().take(3) {
                                ui.add(egui::Label::new(RichText::new(format!("Sai do risco: {}", risk.title)).small().weak()).wrap());
                            }
                            if impact.cleared_risks.len() > 3 { widgets::small_muted(ui, format!("e mais {}", impact.cleared_risks.len() - 3)); }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Avisos antes do início planejado:");
                            for (minutes, label) in reminder_options(&task.reminder_offsets_minutes) {
                                let mut selected = task.reminder_offsets_minutes.contains(&minutes);
                                if ui.checkbox(&mut selected, label).changed() {
                                    if selected { task.reminder_offsets_minutes.push(minutes); }
                                    else { task.reminder_offsets_minutes.retain(|v| *v != minutes); }
                                }
                            }
                        });
                        widgets::small_muted(ui, REMINDER_FORM_HINT);
                        let parent_before = task.parent_task_id;
                        egui::ComboBox::from_id_salt(("task-parent", task_id))
                            .selected_text(task.parent_task_id.and_then(|id| tasks.iter().find(|t| t.id == id)).map(|t| t.title.as_str()).unwrap_or("Sem tarefa pai"))
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut task.parent_task_id, None, "Sem tarefa pai");
                                for candidate in tasks.iter().filter(|t| t.id != task_id) {
                                    ui.selectable_value(&mut task.parent_task_id, Some(candidate.id), &candidate.title);
                                }
                            });
                        // A new subtask shows the project of its parent already chosen
                        // (the library applies the same rule when it is saved).
                        if task_id == 0 && task.parent_task_id != parent_before {
                            let parent_project = task.parent_task_id.and_then(|id| tasks.iter().find(|t| t.id == id)).map(|t| t.project_uid.as_str());
                            task.project_uid = crate::project_ui::inherited_project(&task.project_uid, parent_project);
                        }
                        if task_id > 0 {
                            let children: Vec<_> = tasks.iter().filter(|t| t.parent_task_id == Some(task_id)).collect();
                            if !children.is_empty() {
                                ui.label(format!("Subtarefas: {}/{} concluídas", children.iter().filter(|t| t.is_done()).count(), children.len()));
                                for child in children { chain_row(ui, child, &mut open_task); }
                            }
                        }
                        ui.add_space(S2);
                        widgets::field_label(ui, "Projeto");
                        crate::project_ui::project_picker(ui, ("task-project", task_id), &mut task.project_uid, &projects, &projects_in_trash);
                        ui.add_space(S2);
                        two_columns(
                            ui,
                            0.55,
                            |ui| {
                                widgets::field_label(ui, "Responsável");
                                ui.horizontal(|ui| {
                                    let width = (ui.available_width() - 52.0).max(60.0);
                                    ui.add(egui::TextEdit::singleline(&mut task.assignee).desired_width(width));
                                    if ui
                                        .add(widgets::secondary("Eu"))
                                        .on_hover_text(format!("Atribuir a {current_actor}"))
                                        .clicked()
                                    {
                                        task.assignee = current_actor.clone();
                                    }
                                });
                            },
                            |ui| {
                                widgets::field_label(ui, "Situação");
                                egui::ComboBox::from_id_salt("Situação")
                                    .selected_text(crate::tasks::status_label(&task.status).to_owned())
                                    .width(ui.available_width() - 24.0)
                                    .show_ui(ui, |ui| {
                                        for choice in ["pendente", "em analise", "aguardando", "concluida"] {
                                            ui.selectable_value(
                                                &mut task.status,
                                                choice.to_string(),
                                                crate::tasks::status_label(choice),
                                            );
                                        }
                                    });
                            },
                        );
                        ui.add_space(S2);
                        widgets::field_label(ui, "Categorias");
                        let mut picked = crate::category_ui::category_picker(
                            ui,
                            ("task-categories", task_id),
                            &mut task.categories,
                            &categories,
                            &categories_in_trash,
                        );
                        if let Err(error) = picked.finish(store, &mut task.categories, &categories) {
                            category_error = Some(error);
                        }
                        manage_categories |= picked.manage;
                        ui.add_space(S2);
                        widgets::field_label(ui, "Ação");
                        egui::ComboBox::from_id_salt("Ação")
                            .selected_text(crate::tasks::action_label(&task.action).to_owned())
                            .width(ui.available_width() - 24.0)
                            .show_ui(ui, |ui| {
                                for choice in crate::tasks::ACTIONS {
                                    // Triage is about a document.
                                    if document_id.is_none() && *choice == "triar" && task.action != "triar" {
                                        continue;
                                    }
                                    ui.selectable_value(
                                        &mut task.action,
                                        choice.to_string(),
                                        crate::tasks::action_label(choice),
                                    );
                                }
                            });
                        ui.add_space(S2);
                        widgets::field_label(ui, "Observações");
                        ui.add(
                            egui::TextEdit::multiline(&mut task.notes)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        if let Some(at) = &task.completed_at {
                            widgets::small_muted(ui, format!("Concluída em {}", crate::labels::datetime(at)));
                        }
                        ui.add_space(S2);
                        ui.separator();
                        ui.add_space(S1);
                        #[allow(unused_mut)]
                        let mut more = egui::CollapsingHeader::new(
                            RichText::new("Mais detalhes").font(theme::font_strong(theme::SIZE_BODY)),
                        )
                        .id_salt(("task-more", task_id));
                        #[cfg(feature = "shots")]
                        if force_details {
                            more = more.open(Some(true));
                        }
                        more.show(ui, |ui| {
                            widgets::small_muted(
                                ui,
                                "Lembrete antigo, como foi concluída, providências, dependências e anexos.",
                            );
                            ui.add_space(S1);
                            if !task.reminder_date.is_empty() {
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(format!("Lembrete antigo: a partir de {}", crate::labels::date(&task.reminder_date)));
                                    if ui.add(widgets::quiet("Apagar lembrete")).clicked() { task.reminder_date.clear(); }
                                });
                                widgets::small_muted(ui, "Para lembrar, use o planejamento e os avisos.");
                                ui.add_space(S2);
                            }
                            ui.horizontal(|ui| {
                                widgets::field_label(ui, "Como foi concluída");
                                crate::help_ui::help(ui, "O desfecho da tarefa, para consultar depois: por exemplo, o número do ofício de resposta e a data de envio.");
                            });
                            ui.add(
                                egui::TextEdit::multiline(&mut task.outcome)
                                    .desired_rows(2)
                                    .desired_width(f32::INFINITY),
                            );
                            ui.add_space(S2);
                            ui.collapsing("Lista de providências", |ui| {
                                let mut remove = None;
                                let mut edited = false;
                                for (index, (done, text)) in task.checklist.iter_mut().enumerate() {
                                    ui.horizontal(|ui| {
                                        edited |= ui.checkbox(done, "").changed();
                                        edited |= ui
                                            .add(
                                                egui::TextEdit::singleline(text)
                                                    .desired_width((ui.available_width() - 40.0).max(60.0)),
                                            )
                                            .changed();
                                        if widgets::icon_button(ui, icon::CLOSE, "Remover etapa").clicked() {
                                            remove = Some(index);
                                        }
                                    });
                                }
                                if let Some(index) = remove {
                                    let step = task.checklist.remove(index);
                                    self.removed_step = Some((task.id, index, step));
                                    edited = false;
                                }
                                if task.checklist.len() < 100
                                    && ui.add(widgets::secondary(format!("{} Adicionar etapa", icon::PLUS))).clicked()
                                {
                                    task.checklist.push((false, String::new()));
                                    edited = true;
                                }
                                if edited {
                                    self.removed_step = None;
                                }
                                if self.removed_step.as_ref().is_some_and(|(id, _, _)| *id == task.id)
                                    && ui.add(widgets::quiet("Desfazer remoção")).clicked()
                                {
                                    if let Some((_, index, step)) = self.removed_step.take() {
                                        restore_step(&mut task.checklist, index, step);
                                    }
                                }
                            });
                            if let Some(doc) = document_id.and_then(|id| store.load_document(id).ok()) {
                                if let Some(analysis) = doc.analysis {
                                    ui.horizontal_wrapped(|ui| {
                                        widgets::small_muted(
                                            ui,
                                            format!(
                                                "{} Sugestão da IA: prioridade {} • prazo mencionado: {}{}",
                                                icon::AI,
                                                crate::labels::priority(&analysis.priority),
                                                analysis
                                                    .deadline_candidate
                                                    .as_deref()
                                                    .unwrap_or("não identificado"),
                                                if doc.summary.analysis_stale {
                                                    " • análise desatualizada"
                                                } else {
                                                    ""
                                                }
                                            ),
                                        );
                                        if !doc.summary.analysis_stale
                                            && ui.add(widgets::quiet("Usar prioridade sugerida")).clicked()
                                        {
                                            task.priority = analysis.priority;
                                        }
                                    });
                                }
                            }
                            if let Some(context) = document_id.and_then(|id| store.load_work_context(id).ok()) {
                                let action = match context.purpose.as_str() {
                                    "ciencia e download" => "tomar ciencia",
                                    "responder" => "responder",
                                    "examinar" => "examinar",
                                    "encaminhar" => "encaminhar",
                                    "acompanhar" => "acompanhar",
                                    _ => "",
                                };
                                ui.horizontal_wrapped(|ui| {
                                    if !action.is_empty()
                                        && ui
                                            .add(widgets::quiet(format!(
                                                "Usar a finalidade da ficha: {}",
                                                crate::tasks::action_label(action)
                                            )))
                                            .on_hover_text("Define a ação da tarefa. O título só é preenchido se estiver vazio.")
                                            .clicked()
                                    {
                                        task.action = action.into();
                                        if task.title.trim().is_empty() {
                                            task.title =
                                                format!("{} o documento", crate::tasks::action_label(action));
                                        }
                                    }
                                    if !context.priority.is_empty()
                                        && ui
                                            .add(widgets::quiet(format!(
                                                "Usar a prioridade da ficha: {}",
                                                crate::labels::priority(&context.priority)
                                            )))
                                            .clicked()
                                    {
                                        task.priority = context.priority;
                                    }
                                });
                            }
                            ui.collapsing("Depende de outras tarefas", |ui| {
                                widgets::small_muted(ui, "Uma tarefa só pode ser concluída depois das tarefas de que ela depende. As que já dependem desta aparecem desativadas: marcá-las criaria um ciclo.");
                                // Marking a task that already waits for this one would
                                // close a loop; saving would refuse it anyway.
                                let cycle_makers: std::collections::BTreeSet<i64> = if task_id > 0 {
                                    deps.descendants(task_id).iter().map(|t| t.id).collect()
                                } else {
                                    Default::default()
                                };
                                // A filter, kept in egui memory per task form: with dozens of
                                // tasks, scrolling a short list to find one is slow.
                                let filter_id = egui::Id::unique(("dependency-filter", task_id));
                                let mut filter: String =
                                    ui.data(|d| d.get_temp(filter_id)).unwrap_or_default();
                                ui.add(
                                    egui::TextEdit::singleline(&mut filter)
                                        .hint_text("Filtrar tarefas pelo título")
                                        .desired_width(f32::INFINITY),
                                );
                                ui.data_mut(|d| d.insert_temp(filter_id, filter.clone()));
                                let needle = crate::labels::fold(filter.trim());
                                let mut options: Vec<&Task> = tasks
                                    .iter()
                                    .filter(|t| t.id != task_id)
                                    // The ones already marked stay visible whatever the filter.
                                    .filter(|t| {
                                        needle.is_empty()
                                            || task.dependencies.contains(&t.id)
                                            || crate::labels::fold(&t.title).contains(&needle)
                                    })
                                    .collect();
                                // Marked first, then the open ones; concluded last, greyed.
                                options.sort_by_key(|t| {
                                    (!task.dependencies.contains(&t.id), t.status == "concluida")
                                });
                                if options.is_empty() {
                                    widgets::small_muted(ui, "Nenhuma tarefa com esse título.");
                                }
                                // Inside the task panel's own scroll, a nested list shrinks to the
                                // space left on screen (about a line and a half): give it a real
                                // height of its own, about eight lines.
                                egui::ScrollArea::vertical()
                                    .id_salt("dependency-options")
                                    .min_scrolled_height(220.0)
                                    .max_height(220.0)
                                    .show(ui, |ui| {
                                    for previous in options {
                                        let mut checked = task.dependencies.contains(&previous.id);
                                        let would_cycle = cycle_makers.contains(&previous.id);
                                        let label = format!(
                                            "{} — {}",
                                            previous.title,
                                            crate::tasks::status_label(&previous.status)
                                        );
                                        let text = if previous.status == "concluida" {
                                            RichText::new(label).color(c().muted)
                                        } else {
                                            RichText::new(label)
                                        };
                                        let response = ui.add_enabled(
                                            !would_cycle || checked,
                                            egui::Checkbox::new(&mut checked, text),
                                        );
                                        let response = if would_cycle {
                                            response.on_disabled_hover_text(format!(
                                                "“{}” já depende desta tarefa (direta ou indiretamente). Marcá-la criaria um ciclo.",
                                                previous.title
                                            ))
                                        } else {
                                            response
                                        };
                                        if response.changed() {
                                            if checked {
                                                task.dependencies.push(previous.id);
                                            } else {
                                                task.dependencies.retain(|id| *id != previous.id);
                                            }
                                        }
                                    }
                                });
                                for missing in task.dependencies.clone() {
                                    if !tasks.iter().any(|t| t.id == missing)
                                        && ui
                                            .add(widgets::secondary("Remover dependência de tarefa que não está mais disponível"))
                                            .clicked()
                                    {
                                        task.dependencies.retain(|id| *id != missing);
                                    }
                                }
                            });
                            if task_id > 0 {
                                let before = deps.ancestors(task_id);
                                let after = deps.descendants(task_id);
                                if !before.is_empty() || !after.is_empty() {
                                    ui.add_space(S2);
                                    ui.horizontal_wrapped(|ui| {
                                        widgets::field_label(ui, "Cadeia de dependências");
                                        crate::help_ui::help(ui,
                                            "Tudo o que vem antes desta tarefa (em qualquer nível) e tudo o que espera por ela. Para mudar as dependências diretas, use “Mais detalhes ▸ Depende de outras tarefas”.",
                                        );
                                    });
                                    if !before.is_empty() {
                                        widgets::small_muted(ui, "Antes desta (precisam ser concluídas primeiro):");
                                        for previous in &before {
                                            chain_row(ui, previous, &mut open_task);
                                        }
                                    }
                                    if !after.is_empty() {
                                        widgets::small_muted(ui, "Depois desta (esperam por ela):");
                                        for next in &after {
                                            chain_row(ui, next, &mut open_task);
                                        }
                                    }
                                }
                            }
                            ui.add_space(S2);
                            widgets::field_label(ui, "Anexos");
                            if task_id > 0 {
                                self.attachments
                                    .show(ui, store, crate::attachments::Owner::Task(task_id), false);
                            } else {
                                widgets::small_muted(ui, "Salve a tarefa para poder anexar arquivos a ela.");
                            }
                        });
                    });
            });
        if let Some(error) = category_error {
            self.notice(error, true);
        }
        if manage_categories {
            self.open_categories = true;
        }
        if let Some(link) = new_link {
            self.set_new_task_link(link);
        }
        if let Some(target) = relink {
            let name = target.map(|id| {
                documents
                    .iter()
                    .find(|d| d.id == id)
                    .map(|d| d.document_number.clone())
                    .unwrap_or_else(|| "o documento".to_owned())
            });
            self.apply_relink(store, task_id, target, name);
        }
        if open_task.is_some() {
            self.open_task_requested = open_task;
        }
        if delete {
            self.trash_requested = Some(crate::trash::Target {
                kind: crate::trash::Kind::Task,
                id: task_id,
            });
        }
        if merge {
            self.merge_conflict();
        }
        if theirs {
            self.take_theirs();
        }
        if save {
            // The panel already shows the reason when saving fails.
            let _ = self.save_draft(store);
        }
        if cancel {
            self.discard_draft();
        }
        if conclude {
            let _ = self.apply_status_change(store, task_id, true);
        }
        if close && !self.dirty() && !self.attachments.dirty() {
            self.close_form();
        }
        open
    }

    /// Chooses the document of the new task in the form (`None`: no
    /// document). A task nobody has touched is replaced by the blank one for
    /// that choice (the triage title belongs to a document, not to a task
    /// without one); an edited one keeps what was typed.
    fn set_new_task_link(&mut self, document_id: Option<i64>) {
        let Some(task) = &mut self.draft else {
            return;
        };
        if task.id != 0 {
            return;
        }
        if is_untouched_blank(task) {
            *task = Task::blank(document_id);
        } else {
            task.document_id = document_id;
            if document_id.is_none() && task.action == "triar" {
                task.action = "examinar".into();
            }
        }
        self.focus_title = true;
    }

    /// Moves the open (saved, unedited) task to another document or to none,
    /// and shows it again as it is now stored.
    fn apply_relink(
        &mut self,
        store: &mut Store,
        task_id: i64,
        target: Option<i64>,
        name: Option<String>,
    ) {
        if self.dirty() || task_id == 0 {
            return;
        }
        // The version alone never proves the task is the one shown: the
        // task saved now is compared with what the ficha read. The same
        // (only the version moved): moved on the current version. Another
        // content: nothing is moved, and the ficha (with nothing typed in
        // it) shows the task as saved now, for the person to choose again.
        let mut expected = self.base_version;
        if self.original.is_some() {
            match self.look_at_conflict(store, task_id) {
                Some(Ok((version, _))) => expected = Some(version),
                Some(Err(conflict)) => {
                    let by = conflict.by.clone();
                    self.draft = Some(conflict.current.clone());
                    self.original = Some(conflict.current);
                    self.base_version = Some(conflict.version);
                    self.notice(
                        format!(
                            "O documento da tarefa não foi trocado: esta tarefa foi alterada {by} depois que você a abriu. A ficha agora mostra a tarefa como está salva; escolha o documento de novo, se ainda for o caso."
                        ),
                        true,
                    );
                    return;
                }
                None => {}
            }
        }
        match store.relink_task(task_id, target, expected) {
            Ok(id) => {
                let task = store
                    .list_tasks()
                    .ok()
                    .and_then(|tasks| tasks.into_iter().find(|t| t.id == id));
                if task.is_some() {
                    self.draft = task.clone();
                    self.original = task;
                }
                self.base_version = store.item_version("task", id).ok().map(|v| v.version);
                self.batch_undo = None;
                self.notice(
                    match name {
                        Some(number) => format!("Tarefa vinculada a {number}."),
                        None => "Tarefa desvinculada: agora está sem documento.".to_owned(),
                    },
                    false,
                );
            }
            Err(error) => self.notice(
                format!("Não foi possível trocar o documento da tarefa: {error}"),
                true,
            ),
        }
    }

    fn apply_status_change(
        &mut self,
        store: &mut Store,
        id: i64,
        complete: bool,
    ) -> Result<(), String> {
        let before = if complete {
            store
                .list_tasks()
                .ok()
                .and_then(|tasks| tasks.into_iter().find(|t| t.id == id))
        } else {
            None
        };
        let result = if complete {
            store.complete_task(id)
        } else {
            store.reopen_task(id)
        };
        match result {
            Ok(updated) => {
                self.batch_undo = None;
                if complete {
                    self.concluded = before;
                }
                if self.draft.as_ref().is_some_and(|t| t.id == id) {
                    // As the list reads it: what a later save compares with.
                    let stored = store
                        .list_tasks()
                        .ok()
                        .and_then(|tasks| tasks.into_iter().find(|t| t.id == id))
                        .unwrap_or_else(|| updated.clone());
                    self.draft = Some(stored.clone());
                    self.original = Some(stored);
                    self.base_version = store.item_version("task", id).ok().map(|v| v.version);
                }
                let mut text = if complete {
                    format!("Tarefa concluída: {}", updated.title)
                } else {
                    format!("Tarefa reaberta: {}", updated.title)
                };
                for note in store.take_cascade_notes() {
                    text.push_str(" • ");
                    text.push_str(&note);
                }
                self.notice(text, false);
                Ok(())
            }
            Err(e) => {
                let text = format!(
                    "Não foi possível {} a tarefa: {e}",
                    if complete { "concluir" } else { "reabrir" }
                );
                self.notice(text.clone(), true);
                Err(text)
            }
        }
    }
}

#[cfg(test)]
mod navigation_tests {
    #[test]
    fn planning_helpers() {
        use super::*;
        assert!(planned_end_after_due("2026-11-04T18:00", "2026-11-03"));
        assert!(!planned_end_after_due("2026-11-03T18:00", "2026-11-03"));
        assert!(!planned_end_after_due("2026-11-04T00:00", "2026-11-03"));
        assert!(planned_end_after_due("2026-11-04T00:01", "2026-11-03"));
        assert!(!planned_end_after_due("invalid", "2026-11-03"));
        let options = reminder_options(&[15, 60, 15, 1440]);
        assert!(options.contains(&(15, "15 min antes (antigo)".into())));
        assert!(options.contains(&(60, "1 hora antes (antigo)".into())));
        assert_eq!(options.len(), 5);
        assert_eq!(reminder_options(&[]).len(), 3);
        assert!(REMINDER_FORM_HINT.contains("prazo de entrega é lembrado pelo resumo diário"));
    }
    #[test]
    fn ready_to_start_view() {
        use super::*;
        let mut task = Task::new(1);
        let categories = CategoryFilter::default();
        let scope = Scope {
            document: None,
            query: "",
            show_done: false,
            today: "2026-11-18",
            week: "2026-11-25",
            categories: &categories,
            project: &crate::project_ui::NO_PROJECT_FILTER,
            attrs: &crate::task_filters::NO_ATTR_FILTER,
        };
        let deps = crate::tasks::Dependencies::new(&[]);
        task.scheduled_start = "2026-11-18T09:00".into();
        assert!(in_view(6, &task, None, &deps, &scope));
        task.scheduled_start = "2026-11-19T09:00".into();
        assert!(!in_view(6, &task, None, &deps, &scope));
        task.reminder_date = "2026-11-17".into();
        assert!(in_view(6, &task, None, &deps, &scope));
        task.status = "concluida".into();
        assert!(!in_view(6, &task, None, &deps, &scope));
    }

    use super::*;

    #[test]
    fn the_reminder_hint_names_the_real_switch_and_the_open_app() {
        // The hint quotes the checkbox of Ajustes: it must follow its text.
        let settings = include_str!("app/settings.rs");
        assert!(settings.contains("\"Ativar resumo diário e avisos das tarefas\""));
        assert!(REMINDER_FORM_HINT.contains("“Ativar resumo diário e avisos das tarefas”"));
        assert!(REMINDER_FORM_HINT.starts_with("O aviso aparece com o Ponte aberto"));
        assert!(REMINDER_FORM_HINT.contains("Ajustes ▸ Lembretes de prazos"));
        assert!(settings.contains("widgets::section(ui, \"Lembretes de prazos\")"));
    }

    fn task(id: i64, document: i64, due: &str, status: &str) -> Task {
        let mut t = Task::new(document);
        t.id = id;
        t.title = format!("Tarefa {id}");
        t.due_date = due.into();
        t.status = status.into();
        if status == "concluida" {
            t.completed_at = Some("2026-11-01T10:00:00".into());
        }
        t
    }

    fn scope<'a>(document: Option<i64>, query: &'a str, show_done: bool) -> Scope<'a> {
        Scope {
            document,
            query,
            show_done,
            today: "2026-11-10",
            week: "2026-11-17",
            categories: &crate::category_ui::NO_CATEGORY_FILTER,
            project: &crate::project_ui::NO_PROJECT_FILTER,
            attrs: &crate::task_filters::NO_ATTR_FILTER,
        }
    }

    #[test]
    fn the_attribute_filters_narrow_the_list_and_the_counts() {
        use crate::task_filters::{AssigneeFilter, AttrFilter};
        let mut mine = task(1, 1, "2026-11-10", "pendente");
        mine.assignee = "Ana".into();
        mine.priority = "alta".into();
        let mut other = task(2, 1, "2026-11-10", "aguardando");
        other.assignee = "Rui".into();
        let tasks = vec![mine, other];
        let deps = crate::tasks::Dependencies::new(&tasks);
        let attrs = AttrFilter {
            assignee: AssigneeFilter::Named("ana".into()),
            priority: Some("alta".into()),
            status: Some("pendente".into()),
        };
        let narrowed = Scope {
            attrs: &attrs,
            ..scope(None, "", false)
        };
        assert!(in_scope(&tasks[0], None, None, &narrowed));
        assert!(!in_scope(&tasks[1], None, None, &narrowed));
        assert_eq!(
            view_counts(
                &tasks,
                &DocumentIndex::new(),
                &Contexts::new(),
                &deps,
                &narrowed
            ),
            [1, 1, 1, 0]
        );
        let none = AttrFilter {
            status: Some("em analise".into()),
            ..AttrFilter::default()
        };
        let empty = Scope {
            attrs: &none,
            ..scope(None, "", false)
        };
        assert_eq!(
            view_counts(
                &tasks,
                &DocumentIndex::new(),
                &Contexts::new(),
                &deps,
                &empty
            ),
            [0, 0, 0, 0]
        );
    }

    fn store_with_task_of(assignee: &str) -> (tempfile::TempDir, Store, i64) {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("filtros.sqlite3")).unwrap();
        let mut task = Task::standalone();
        task.title = "Da Ana".into();
        task.assignee = assignee.into();
        let id = store.save_task(&task).unwrap();
        (dir, store, id)
    }

    #[test]
    fn a_new_task_is_not_hidden_by_the_attribute_filters() {
        let (_dir, mut store, _) = store_with_task_of("Ana");
        let mut panel = TaskPanel::default();
        panel.attrs.assignee = crate::task_filters::AssigneeFilter::Named("Ana".into());
        panel.attrs.priority = Some("urgente".into());
        panel.attrs.status = Some("aguardando".into());
        assert!(panel.start_new(None));
        assert!(!panel.attrs.is_active(), "the chips show the filters off");
        panel.draft.as_mut().unwrap().title = "Sem responsável ainda".into();
        panel.save_draft(&mut store).unwrap();
        panel.ensure_view(&store);
        let derived = panel.derived.as_ref().unwrap();
        assert_eq!(derived.visible.len(), 2, "the new task is in the list");

        // The same for a captured one.
        panel.attrs.priority = Some("alta".into());
        panel.close_form();
        assert!(panel.start_new_captured("Do Hoje", "2026-12-01"));
        assert!(!panel.attrs.is_active());
    }

    #[test]
    fn opening_a_task_from_elsewhere_lifts_the_attribute_filters() {
        let (_dir, store, id) = store_with_task_of("Rui");
        let task = store.list_tasks().unwrap().remove(0);
        assert_eq!(task.id, id);
        let mut panel = TaskPanel::default();
        panel.attrs.priority = Some("urgente".into());
        assert!(panel.open_task(&task, &store));
        assert!(!panel.attrs.is_active());
        panel.close_form();
        panel.attrs.status = Some("aguardando".into());
        assert!(panel.focus_task(&task));
        assert!(!panel.attrs.is_active());
    }

    /// F6b (§6.1): um filtro guardado não volta a escolher um projeto ou
    /// uma categoria que estão na Lixeira.
    #[test]
    fn f6_saved_filters_leave_out_the_lixeira() {
        let (_dir, mut store, _) = store_with_task_of("Ana");
        let project = store
            .save_project(&crate::projects::Project::new("Projeto P"))
            .unwrap()
            .uid;
        let category = store
            .save_category(&crate::categories::Category {
                name: "Urgente".into(),
                ..Default::default()
            })
            .unwrap()
            .uid;
        store.delete_project(&project).unwrap();
        store.delete_category(&category).unwrap();
        let mut panel = TaskPanel::default();
        panel.restore_from(
            &store,
            Some(crate::task_filters::Saved {
                categories: vec![category],
                project: Some(project),
                ..Default::default()
            }),
        );
        assert!(panel.category_filter.chosen.is_empty());
        assert_eq!(panel.project_filter, ProjectFilter::Any);
    }

    #[test]
    fn a_task_opened_before_the_first_draw_beats_the_saved_filters() {
        use crate::task_filters::Saved;
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        // The program opens a task from an atendimento first...
        assert!(panel.focus_task(&task));
        // ...and only then are the saved choices read.
        let saved = Saved {
            view: 4,
            assignee: Some("Ana".into()),
            priority: Some("urgente".into()),
            ..Saved::default()
        };
        panel.restore_from(&store, Some(saved));
        assert_eq!(panel.view, 0);
        // The task is Ana's and "normal": only the priority filter hid it.
        assert!(panel.attrs.is_mine("Ana"));
        assert_eq!(panel.attrs.priority, None);
        panel.ensure_view(&store);
        assert_eq!(panel.derived.as_ref().unwrap().visible.len(), 1);
        assert_eq!(
            panel.prefs_to_save(),
            None,
            "what the program did is not the person's choice"
        );
    }

    #[test]
    fn clicking_a_task_of_the_list_changes_no_filter() {
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        panel.restore_from(&store, None);
        panel.view = 2;
        panel.attrs.assignee = crate::task_filters::AssigneeFilter::Named("Ana".into());
        panel.attrs.priority = Some("normal".into());
        panel.attrs.status = Some("pendente".into());
        let before = panel.prefs_now();
        assert!(panel.open_task(&task, &store));
        assert_eq!(panel.prefs_now(), before, "view and filters untouched");
        // Back to the same task from elsewhere: still nothing hides it.
        assert!(panel.open_task(&task, &store));
        assert_eq!(panel.prefs_now(), before);
        // Another task of the chain that the filters would hide: only that
        // filter goes off.
        panel.close_form();
        let mut other = task.clone();
        other.id += 1;
        other.priority = "alta".into();
        assert!(panel.open_task(&other, &store));
        assert_eq!(panel.attrs.priority, None);
        assert!(panel.attrs.is_mine("Ana"));
        assert_eq!(panel.attrs.status.as_deref(), Some("pendente"));
        assert_eq!(panel.view, 2, "a click never changes the view");
    }

    #[test]
    fn a_task_opened_from_another_area_is_not_hidden_by_the_search_or_the_view() {
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        panel.restore_from(&store, None);
        panel.view = 4;
        panel.query = "outra coisa".into();
        assert!(panel.open_task_from_elsewhere(&task, &store));
        assert_eq!(panel.view, 0);
        assert!(panel.query.is_empty());
        panel.ensure_view(&store);
        assert_eq!(panel.derived.as_ref().unwrap().visible.len(), 1);

        // The same task asked for again while it is open and edited.
        panel.draft.as_mut().unwrap().notes = "ainda não salvo".into();
        panel.view = 4;
        panel.query = "outra coisa".into();
        assert!(panel.open_task_from_elsewhere(&task, &store));
        assert_eq!(panel.view, 0);
        assert!(panel.query.is_empty());
        assert_eq!(panel.draft.as_ref().unwrap().notes, "ainda não salvo");
        assert!(panel.focus_task(&task));

        // A click on a row of the list leaves both alone.
        panel.close_form();
        panel.view = 4;
        panel.query = "outra coisa".into();
        assert!(panel.open_task(&task, &store));
        assert_eq!(panel.view, 4);
        assert_eq!(panel.query, "outra coisa");
    }

    #[test]
    fn a_choice_equal_to_what_the_screen_shows_is_still_recorded() {
        use crate::task_filters::Saved;
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        panel.restore_from(
            &store,
            Some(Saved {
                view: 4,
                priority: Some("alta".into()),
                assignee: Some("Ana".into()),
                ..Saved::default()
            }),
        );
        // The task is "normal" and Ana's: opening it from elsewhere lifts the
        // priority and takes the view to Todas, for the session.
        assert!(panel.focus_task(&task));
        assert_eq!(panel.attrs.priority, None);
        assert_eq!(panel.view, 0);
        assert_eq!(panel.prefs_to_save(), None);

        // The person picks "Todas as prioridades" and "Todas" (view): the
        // screen does not change, the choice does.
        panel.attrs.priority = None;
        panel.chose(&[crate::task_filters::Field::Priority]);
        panel.choose_view(0);
        let written = panel.prefs_to_save().expect("explicit choices");
        assert_eq!(written.priority, None);
        assert_eq!(written.view, 0);
        assert_eq!(written.assignee.as_deref(), Some("Ana"), "untouched");

        // "Limpar filtros" with nothing to clear on screen drops the rest.
        let mut other = TaskPanel::default();
        other.restore_from(
            &store,
            Some(Saved {
                priority: Some("alta".into()),
                assignee: Some("Ana".into()),
                ..Saved::default()
            }),
        );
        assert!(other.focus_task(&task));
        other.attrs.assignee = crate::task_filters::AssigneeFilter::Any;
        other.clear_filters();
        let written = other.prefs_to_save().expect("explicit clear");
        assert_eq!(written, Saved::default());
    }

    #[test]
    fn going_back_to_the_task_already_open_lifts_what_hides_it() {
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        panel.restore_from(&store, None);
        assert!(panel.focus_task(&task));
        panel.draft.as_mut().unwrap().notes = "ainda não salvo".into();
        panel.attrs.priority = Some("urgente".into());
        assert!(panel.focus_task(&task), "the same open task");
        assert_eq!(panel.attrs.priority, None);
        assert_eq!(panel.draft.as_ref().unwrap().notes, "ainda não salvo");
    }

    #[test]
    fn a_task_of_a_project_made_before_the_first_draw_is_not_hidden_by_another_project() {
        use crate::task_filters::Saved;
        let (_dir, mut store, _) = store_with_task_of("Ana");
        let project = |name: &str| crate::projects::Project {
            name: name.into(),
            ..Default::default()
        };
        let a = store.save_project(&project("A")).unwrap();
        let b = store.save_project(&project("B")).unwrap();
        let mut panel = TaskPanel::default();
        assert!(panel.start_new_in_project(&b.uid));
        panel.restore_from(
            &store,
            Some(Saved {
                project: Some(a.uid.clone()),
                priority: Some("alta".into()),
                no_category: true,
                ..Saved::default()
            }),
        );
        assert_eq!(panel.project_filter, ProjectFilter::Any);
        // "Sem categoria" does not hide a task with no category: it stays.
        assert!(panel.category_filter.none);
        assert_eq!(panel.attrs.priority, None);
        panel.draft.as_mut().unwrap().title = "Do projeto B".into();
        panel.save_draft(&mut store).unwrap();
        panel.ensure_view(&store);
        assert_eq!(panel.derived.as_ref().unwrap().visible.len(), 2);
        // The file keeps the person's choice.
        assert_eq!(panel.prefs_to_save(), None);

        // With a filter on the very project, it stays on.
        let mut other = TaskPanel::default();
        other.restore_from(
            &store,
            Some(Saved {
                project: Some(b.uid.clone()),
                ..Saved::default()
            }),
        );
        assert!(other.start_new_in_project(&b.uid));
        assert_eq!(other.project_filter, ProjectFilter::Only(b.uid));
    }

    #[test]
    fn a_later_change_of_another_filter_does_not_write_what_navigation_changed() {
        use crate::task_filters::Saved;
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        let saved = Saved {
            view: 4,
            assignee: Some("Rui".into()),
            ..Saved::default()
        };
        // Rui has no task in this library: use Ana, who has.
        let saved = Saved {
            assignee: Some("Ana".into()),
            ..saved
        };
        panel.restore_from(&store, Some(saved.clone()));
        assert!(panel.focus_task(&task), "navigation resets the view");
        assert_eq!(panel.view, 0);
        // The person then picks a category: only that goes into the file.
        panel.category_filter.none = true;
        let written = panel.prefs_to_save().expect("the person changed it");
        assert_eq!(written.view, 4, "the saved view survives");
        assert_eq!(written.assignee.as_deref(), Some("Ana"));
        assert!(written.no_category);
        // The screen keeps showing the effective state, not the saved one.
        assert_eq!(panel.view, 0);
        assert!(panel.category_filter.none);
        // Restarting brings the saved view back.
        let mut again = TaskPanel::default();
        again.restore_from(&store, Some(written));
        assert_eq!(again.view, 4);
    }

    #[test]
    fn a_change_of_the_person_and_a_navigation_before_the_next_frame_both_count() {
        let (_dir, store, _) = store_with_task_of("Ana");
        let task = store.list_tasks().unwrap().remove(0);
        let mut panel = TaskPanel::default();
        panel.restore_from(&store, None);
        panel.attrs.status = Some("pendente".into());
        // A navigation arrives before the frame that would have saved it.
        assert!(panel.focus_task(&task));
        let written = panel.prefs_to_save().expect("the person's change");
        assert_eq!(written.status.as_deref(), Some("pendente"));
    }

    #[test]
    fn the_saved_choices_come_back_and_only_the_persons_changes_are_written() {
        use crate::task_filters::Saved;
        let (_dir, store, _) = store_with_task_of("Ana");
        let mut panel = TaskPanel::default();
        assert_eq!(panel.prefs_to_save(), None, "nothing before they are read");
        let saved = Saved {
            view: 4,
            assignee: Some("Ana".into()),
            status: Some("pendente".into()),
            ..Saved::default()
        };
        panel.restore_from(&store, Some(saved));
        assert_eq!(panel.view, 4);
        assert!(panel.attrs.is_mine("Ana"));
        assert_eq!(panel.prefs_to_save(), None, "just read: nothing to write");

        // The person changes a filter: it is written once.
        panel.attrs.priority = Some("alta".into());
        let written = panel.prefs_to_save().expect("changed");
        assert_eq!(written.priority.as_deref(), Some("alta"));
        assert_eq!(panel.prefs_to_save(), None);

        // The program opens a task: the view reset is not written.
        let task = store.list_tasks().unwrap().remove(0);
        assert!(panel.focus_task(&task));
        assert_eq!(panel.view, 0);
        assert_eq!(panel.prefs_to_save(), None);
    }

    #[test]
    fn a_saved_name_nobody_has_any_more_is_dropped() {
        use crate::task_filters::Saved;
        let (_dir, store, _) = store_with_task_of("Ana");
        let mut panel = TaskPanel::default();
        let saved = Saved {
            assignee: Some("Fulano".into()),
            ..Saved::default()
        };
        panel.restore_from(&store, Some(saved));
        assert!(!panel.attrs.is_active());
    }

    #[test]
    fn chip_counts_respect_unplanned_filter() {
        let mut planned = task(1, 1, "2026-11-10", "pendente");
        planned.scheduled_start = "2026-11-10T09:00".into();
        let tasks = vec![
            planned,
            task(2, 1, "2026-11-10", "pendente"),
            task(3, 1, "2026-11-10", "concluida"),
        ];
        let deps = crate::tasks::Dependencies::new(&tasks);
        let counts = view_counts_filtered(
            &tasks,
            &DocumentIndex::new(),
            &Contexts::new(),
            &deps,
            &scope(None, "", true),
            true,
        );
        assert_eq!(counts[0], 1);
    }

    #[test]
    fn chip_counts_follow_the_list_and_match_the_rail_badge() {
        let tasks = vec![
            task(1, 1, "2026-11-05", "pendente"),
            task(2, 1, "2026-11-10", "pendente"),
            task(3, 2, "2026-11-10", "em analise"),
            task(4, 2, "2026-11-12", "pendente"),
            task(5, 2, "", "pendente"),
            task(6, 1, "2026-11-01", "concluida"),
        ];
        let deps = crate::tasks::Dependencies::new(&tasks);
        let documents = DocumentIndex::new();
        let contexts = Contexts::new();
        let none = scope(None, "", false);
        let [all, today, week, overdue] = view_counts(&tasks, &documents, &contexts, &deps, &none);
        assert_eq!([all, today, week, overdue], [5, 2, 3, 1]);
        // Same rule the rail badge uses: open, with a deadline up to today.
        let badge = tasks
            .iter()
            .filter(|t| {
                t.completed_at.is_none()
                    && !t.due_date.is_empty()
                    && t.due_date.as_str() <= "2026-11-10"
            })
            .count();
        assert_eq!(overdue + today, badge);
        // Narrowed to one document.
        let narrowed = scope(Some(2), "", false);
        assert_eq!(
            view_counts(&tasks, &documents, &contexts, &deps, &narrowed),
            [3, 1, 2, 0]
        );
        // Concluded tasks count in "Todas" only when shown.
        let with_done = scope(None, "", true);
        assert_eq!(
            view_counts(&tasks, &documents, &contexts, &deps, &with_done)[0],
            6
        );
        // A search narrows every count (title "Tarefa 4").
        let searching = scope(None, "tarefa 4", false);
        assert_eq!(
            view_counts(&tasks, &documents, &contexts, &deps, &searching),
            [1, 0, 1, 0]
        );
    }

    #[test]
    fn opens_unfiltered_even_when_a_document_is_selected() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tasks-ui-open.sqlite3")).unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let mut panel = TaskPanel::default();
        // `show` no longer reads the selected document into the filter (a
        // drawing test is not possible without a window), so a fresh panel
        // that loads the library has no filter.
        panel.reload(&store);
        assert_eq!(panel.document_filter(), None);
        assert!(!panel.data.tasks.is_empty(), "the list holds every task");
        panel.focus_document(document);
        assert_eq!(panel.document_filter(), Some(document));
        panel.clear_document_filter();
        assert_eq!(panel.document_filter(), None);
    }

    #[test]
    fn removed_checklist_step_goes_back_to_its_place() {
        let mut list = vec![
            (false, "a".to_owned()),
            (true, "b".to_owned()),
            (false, "c".to_owned()),
        ];
        let step = list.remove(1);
        restore_step(&mut list, 1, step);
        assert_eq!(
            list,
            vec![
                (false, "a".to_owned()),
                (true, "b".to_owned()),
                (false, "c".to_owned())
            ]
        );
        let step = list.remove(2);
        list.clear();
        restore_step(&mut list, 2, step);
        assert_eq!(list, vec![(false, "c".to_owned())]);
    }

    #[test]
    fn a_captured_task_opens_filled_in_and_unsaved() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("captura.sqlite3")).unwrap();
        let before = store.list_tasks().unwrap().len();
        let mut panel = TaskPanel::default();
        assert!(panel.start_new_captured("revisar parecer", "2026-12-15"));
        let draft = panel.draft.as_ref().unwrap();
        assert_eq!(draft.title, "revisar parecer");
        assert_eq!(draft.due_date, "2026-12-15");
        assert_eq!(draft.document_id, None);
        assert_eq!(draft.id, 0, "not saved");
        assert!(panel.dirty(), "the guard protects it from now on");
        assert_eq!(store.list_tasks().unwrap().len(), before);
        // With the form dirty, another capture is refused untouched.
        assert!(!panel.start_new_captured("outra", ""));
        assert_eq!(panel.draft.as_ref().unwrap().title, "revisar parecer");
    }

    #[test]
    fn escape_never_closes_a_dirty_task() {
        let mut panel = TaskPanel::default();
        assert!(!panel.key_escape(), "nothing open: Esc is not ours");
        let mut open = Task::new(1);
        open.id = 10;
        assert!(panel.focus_task(&open));
        assert!(panel.key_escape());
        assert!(panel.draft.is_none(), "a clean panel closes");
        assert!(panel.focus_task(&open));
        panel.draft.as_mut().unwrap().notes = "ainda escrevendo".into();
        assert!(panel.key_escape(), "handled, even though it stays open");
        assert_eq!(
            panel.message,
            "Há alterações não salvas. Salve ou cancele para fechar."
        );
        assert!(!panel.message_is_error);
        assert!(panel.draft.is_some());
        assert!(panel.dirty());
        assert_eq!(panel.open_task_id(), Some(10));
        panel.key_new(None);
        assert_eq!(panel.take_blocked(), Some(Intent::New(None)));
        // The document last opened in Documentos does not decide...
        panel.key_new(Some(1));
        assert_eq!(panel.take_blocked(), Some(Intent::New(None)));
        // ...the one the list is narrowed to does.
        panel.document_filter = Some(1);
        panel.key_new(None);
        assert_eq!(panel.take_blocked(), Some(Intent::New(Some(1))));
    }

    #[test]
    fn conclusion_is_recorded_once_and_can_be_undone() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tasks-ui-undo.sqlite3")).unwrap();
        store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        let id = store.list_tasks().unwrap()[0].id;
        let mut panel = TaskPanel::default();
        panel.apply_status_change(&mut store, id, true).unwrap();
        let before = panel.take_concluded().expect("recorded");
        assert_eq!((before.id, before.status.as_str()), (id, "pendente"));
        assert!(panel.take_concluded().is_none(), "returned once");
        assert_eq!(store.list_tasks().unwrap()[0].status, "concluida");
        panel.undo_conclude(&mut store, id).unwrap();
        assert_eq!(store.list_tasks().unwrap()[0].status, "pendente");
        assert!(panel.undo_conclude(&mut store, id).is_err());
    }

    #[test]
    fn empty_lists_say_why() {
        assert!(empty_text("ofício", false, false, 0, false).contains("“ofício”"));
        assert!(empty_text("", true, false, 0, false).contains("Este documento"));
        assert!(empty_text("", false, true, 0, false).starts_with("Ainda não há tarefas"));
        assert_eq!(
            empty_text("", false, false, 4, false),
            "Nenhuma tarefa atrasada."
        );
    }

    #[test]
    fn navigation_filters_without_losing_unsaved_task() {
        let mut panel = TaskPanel::default();
        let mut first = Task::new(1);
        first.id = 10;
        assert!(panel.focus_task(&first));
        panel.draft.as_mut().unwrap().notes = "Edição ainda não salva".into();
        let mut other = Task::new(2);
        other.id = 20;
        assert!(!panel.focus_task(&other));
        panel.focus_document(2);
        assert_eq!(
            panel.draft.as_ref().unwrap().notes,
            "Edição ainda não salva"
        );
        assert!(panel.focus_task(&first));
        assert!(panel.dirty());
        assert!(
            !panel.start_new(Some(3)),
            "a pending edit is never discarded"
        );
    }

    #[test]
    fn leaving_an_unsaved_task_is_a_question_not_a_silent_loss() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("tasks-ui.sqlite3")).unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let mut panel = TaskPanel::default();

        // A new task with text typed in: the question names it.
        assert!(panel.start_new(Some(document)));
        assert_eq!(
            panel.editing_title().as_deref(),
            None,
            "a blank new task has nothing to lose"
        );
        panel.draft.as_mut().unwrap().title = "Responder ao ofício".into();
        assert_eq!(
            panel.editing_title().as_deref(),
            Some("Responder ao ofício")
        );

        // "Salvar e continuar" saves and leaves nothing pending.
        panel.save_draft(&mut store).unwrap();
        assert!(!panel.dirty());
        let saved = store.list_tasks().unwrap();
        assert!(saved.iter().any(|t| t.title == "Responder ao ofício"));

        // A refused save keeps the edit and explains.
        panel.draft.as_mut().unwrap().title = "   ".into();
        let error = panel.save_draft(&mut store).unwrap_err();
        assert!(
            error.starts_with("Não foi possível salvar a tarefa:"),
            "{error}"
        );
        assert!(panel.dirty());

        // "Descartar alterações" on an existing task goes back to what is saved.
        panel.discard_draft();
        assert!(!panel.dirty());
        assert_eq!(panel.draft.as_ref().unwrap().title, "Responder ao ofício");

        // Discarding a brand-new task closes the form.
        let mut other = TaskPanel::default();
        assert!(other.start_new(Some(document)));
        other.draft.as_mut().unwrap().notes = "x".into();
        other.discard_draft();
        assert!(other.draft.is_none());

        // Blocked intents are handed to the app instead of being refused with a message.
        panel.draft.as_mut().unwrap().notes = "ainda escrevendo".into();
        assert!(panel.editing_title().is_some());
        assert!(!panel.start_new(Some(document)));
        assert!(
            panel.take_blocked().is_none(),
            "start_new itself does not queue; the panel's button does"
        );
        panel.blocked = Some(Intent::New(Some(document)));
        assert_eq!(panel.take_blocked(), Some(Intent::New(Some(document))));
        assert!(panel.take_blocked().is_none());
    }
}

/// Development only: the views of this screen pictured by `--shots`, by
/// name. The tour calls `shots_open` with each one on a fresh panel.
#[cfg(feature = "shots")]
pub const SHOTS: &[&str] = &[
    "lista",
    "aberta",
    "nova",
    "avulsa",
    "nova-avulsa",
    "vincular",
    "concluidas",
    "detalhes",
    "filtrada",
    "vazia-busca",
    "vazia-lembrete",
    "vazia-documento",
    "selecao",
    "selecao-concluir",
    "selecao-prazo",
    "selecao-excluir",
    "selecao-categoria",
    "selecao-resultado",
    "projeto",
    "projeto-filtro",
    "efeito-mudanca",
];

#[cfg(feature = "shots")]
impl TaskPanel {
    /// Puts the panel in the state called `view` (see `SHOTS`).
    pub fn shots_open(&mut self, store: &mut crate::storage::Store, view: &str) {
        let tasks = store.list_tasks().unwrap_or_default();
        self.document_filter = None;
        match view {
            "filtrada" => {
                let target = store
                    .list_documents("")
                    .unwrap_or_default()
                    .into_iter()
                    .find(|d| d.document_number == "ORG-OFI-2026/00431");
                if let Some(document) = target {
                    self.focus_document(document.id);
                }
            }
            "vazia-busca" => self.query = "parecer jurídico".into(),
            "vazia-lembrete" => self.view = 6,
            "vazia-documento" => {
                let target = store
                    .list_documents("")
                    .unwrap_or_default()
                    .into_iter()
                    .find(|d| d.document_number == "ORG-OFI-2026/00398");
                if let Some(document) = target {
                    self.focus_document(document.id);
                    self.view = 4;
                }
            }
            "aberta" => {
                if let Some(task) = tasks.iter().find(|t| t.overdue()) {
                    self.open_task(task, store);
                }
            }
            "nova" => {
                let target = store
                    .list_documents("")
                    .unwrap_or_default()
                    .into_iter()
                    .find(|d| d.document_number == "ORG-OFI-2026/00431");
                if let Some(document) = target {
                    self.start_new(Some(document.id));
                }
            }
            "avulsa" | "vincular" => {
                if let Some(task) = tasks.iter().find(|t| t.document_id.is_none()) {
                    self.open_task(task, store);
                }
                if view == "vincular" {
                    self.picking = true;
                    self.doc_picker.shots_query(store, "ORG-OFI");
                }
            }
            "nova-avulsa" => {
                self.start_new(None);
            }
            "selecao" | "selecao-concluir" | "selecao-prazo" | "selecao-excluir"
            | "selecao-categoria" | "selecao-resultado" => {
                self.selecting = true;
                let deps = crate::tasks::Dependencies::new(&tasks);
                let open: Vec<&Task> = tasks.iter().filter(|t| t.status != "concluida").collect();
                if view == "selecao-resultado" {
                    // Four concluded, one left because it waits for another
                    // task (what the result line says; nothing is changed).
                    let blocked = open.iter().find(|t| deps.is_blocked(t.id));
                    let title = blocked.map(|t| t.title.clone()).unwrap_or_default();
                    self.selected = blocked.iter().map(|t| t.id).collect();
                    let outcome = batch::Outcome {
                        done: 4,
                        skipped: vec![batch::Skip {
                            id: 0,
                            title,
                            reason: batch::Reason::Blocked,
                        }],
                        ..Default::default()
                    };
                    self.batch_result = Some((
                        batch::message(Some(&batch::Change::Conclude), false, &outcome),
                        Tone::Warn,
                    ));
                    self.batch_undo = Some(BatchUndo {
                        at: std::time::Instant::now(),
                        items: Vec::new(),
                        trash: false,
                    });
                } else {
                    self.selected = open.iter().take(3).map(|t| t.id).collect();
                    let kind = match view {
                        "selecao-concluir" => Some(AskKind::Conclude),
                        "selecao-prazo" => Some(AskKind::Due),
                        "selecao-excluir" => Some(AskKind::Trash),
                        "selecao-categoria" => Some(AskKind::AddCategory),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        if kind == AskKind::Due {
                            self.batch_due = "2026-11-14".into();
                        }
                        if kind == AskKind::AddCategory {
                            self.batch_category = store
                                .list_categories_active()
                                .unwrap_or_default()
                                .first()
                                .map(|c| c.uid.clone())
                                .unwrap_or_default();
                        }
                        let snapshot = batch::snapshot(store, &self.selected, &tasks);
                        self.batch_ask = Some(Ask { kind, snapshot });
                    }
                }
            }
            "concluidas" => {
                self.show_done = true;
                self.shots_scroll = 520.0;
            }
            "detalhes" => {
                let task = tasks
                    .iter()
                    .find(|t| !t.dependencies.is_empty())
                    .or_else(|| tasks.iter().find(|t| t.overdue()));
                if let Some(task) = task {
                    self.open_task(task, store);
                }
                self.shots_details = true;
                self.shots_form_scroll = 330.0;
            }
            "projeto" | "projeto-filtro" | "efeito-mudanca" => {
                let project = store
                    .list_projects_active()
                    .unwrap_or_default()
                    .into_iter()
                    .find(|p| p.status == crate::projects::ProjectStatus::Ativo);
                if view == "projeto-filtro" {
                    if let Some(project) = project {
                        self.project_filter = ProjectFilter::Only(project.uid);
                    }
                    return;
                }
                let title = if view == "efeito-mudanca" {
                    "Pedir os dois veículos à Seção de Transportes"
                } else {
                    "Confirmar a sala da reunião de quinta-feira"
                };
                let Some(task) = tasks.iter().find(|t| t.title == title) else {
                    return;
                };
                self.open_task(task, store);
                if view == "efeito-mudanca" {
                    // The planned end moves a few days: the tasks that wait for
                    // this one move with it (nothing is saved).
                    let end = chrono::Local::now().date_naive() + chrono::Duration::days(6);
                    if let Some(draft) = self.draft.as_mut() {
                        draft.scheduled_end = format!("{}T18:00", end.format("%Y-%m-%d"));
                    }
                    self.shots_form_scroll = 260.0;
                } else {
                    self.shots_form_scroll = 560.0;
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod standalone_tests {
    use super::*;

    fn loose(id: i64, due: &str) -> Task {
        let mut t = Task::standalone();
        t.id = id;
        t.title = format!("Avulsa {id}");
        t.due_date = due.into();
        t
    }

    fn scope(query: &str) -> Scope<'_> {
        Scope {
            document: None,
            query,
            show_done: false,
            today: "2026-11-10",
            week: "2026-11-17",
            categories: &crate::category_ui::NO_CATEGORY_FILTER,
            project: &crate::project_ui::NO_PROJECT_FILTER,
            attrs: &crate::task_filters::NO_ATTR_FILTER,
        }
    }

    #[test]
    fn a_new_task_without_document_is_not_unsaved_work_until_touched() {
        let mut panel = TaskPanel::default();
        assert!(panel.start_new(None));
        assert!(!panel.dirty());
        assert_eq!(panel.draft.as_ref().unwrap().document_id, None);
        assert_ne!(panel.draft.as_ref().unwrap().action, "triar");
        panel.draft.as_mut().unwrap().title = "Renovar o certificado".into();
        assert!(panel.dirty());
        assert!(
            !panel.start_new(Some(3)),
            "a pending edit is never discarded"
        );
        // With nothing typed, the choice of document replaces the blank task.
        let mut panel = TaskPanel::default();
        assert!(panel.start_new(Some(3)));
        panel.set_new_task_link(None);
        assert!(!panel.dirty());
        assert_eq!(panel.draft.as_ref().unwrap().title, "");
        panel.set_new_task_link(Some(5));
        assert!(!panel.dirty());
        assert_eq!(panel.draft.as_ref().unwrap().document_id, Some(5));
        assert_eq!(panel.draft.as_ref().unwrap().action, "triar");
        // What was typed is kept; a triage action never stays on a task
        // without document.
        panel.draft.as_mut().unwrap().title = "Conferir o parecer".into();
        panel.set_new_task_link(None);
        let draft = panel.draft.as_ref().unwrap();
        assert_eq!(draft.title, "Conferir o parecer");
        assert_eq!(draft.document_id, None);
        assert_eq!(draft.action, "examinar");
    }

    #[test]
    fn the_list_treats_a_task_without_document_deliberately() {
        let tasks = vec![loose(1, "2026-11-10")];
        let deps = crate::tasks::Dependencies::new(&tasks);
        let scope_all = scope("");
        // It is counted and listed, never "to triage", and found by
        // "sem documento".
        assert!(in_scope(&tasks[0], None, None, &scope_all));
        assert!(!in_view(1, &tasks[0], None, &deps, &scope_all));
        assert!(in_view(2, &tasks[0], None, &deps, &scope_all));
        assert!(in_scope(&tasks[0], None, None, &scope("sem documento")));
        assert_eq!(
            view_counts(
                &tasks,
                &DocumentIndex::new(),
                &Contexts::new(),
                &deps,
                &scope_all
            ),
            [1, 1, 1, 0]
        );
        // Narrowed to a document, it is out.
        let narrowed = Scope {
            document: Some(1),
            ..scope("")
        };
        assert!(!in_scope(&tasks[0], None, None, &narrowed));
        // Sorted by document, the ones without document come first.
        let mut linked = Task::new(1);
        linked.id = 2;
        let documents = DocumentIndex::new();
        let list = vec![&linked, &tasks[0]];
        let sorted = sort_tasks(list, 2, &documents);
        assert_eq!(sorted[0].id, 1);
    }

    #[test]
    fn relinking_from_the_panel_shows_the_task_again_with_a_notice() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(&dir.path().join("avulsa.sqlite3")).unwrap();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let mut task = Task::standalone();
        task.title = "Pedir a sala".into();
        let id = store.save_task(&task).unwrap();
        let mut panel = TaskPanel::default();
        panel.reload(&store);
        let open = panel
            .data
            .tasks
            .iter()
            .find(|t| t.id == id)
            .unwrap()
            .clone();
        assert!(panel.open_task(&open, &store));
        panel.apply_relink(&mut store, id, Some(document), Some("SEFAZ".into()));
        assert_eq!(panel.draft.as_ref().unwrap().document_id, Some(document));
        assert!(!panel.dirty());
        assert_eq!(panel.message, "Tarefa vinculada a SEFAZ.");
        panel.apply_relink(&mut store, id, None, None);
        assert_eq!(panel.draft.as_ref().unwrap().document_id, None);
        // Refused while the form has unsaved changes.
        panel.draft.as_mut().unwrap().notes = "sem salvar".into();
        panel.apply_relink(&mut store, id, Some(document), Some("SEFAZ".into()));
        assert_eq!(panel.draft.as_ref().unwrap().document_id, None);
    }
}

#[cfg(test)]
mod batch_tests {
    use super::batch::*;
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("batch.sqlite3")).unwrap();
        (dir, store)
    }

    /// A task without document, saved; `after` are the tasks it waits for.
    fn add(store: &mut Store, title: &str, after: &[i64]) -> i64 {
        let mut task = Task::standalone();
        task.title = title.into();
        task.dependencies = after.to_vec();
        store.save_task(&task).unwrap()
    }

    fn get(store: &Store, id: i64) -> Task {
        store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
    }

    fn pick(store: &Store, ids: &[i64]) -> Snapshot {
        snapshot(
            store,
            &ids.iter().copied().collect(),
            &store.list_tasks().unwrap(),
        )
    }

    fn touch(store: &mut Store, id: i64) {
        // Another edit lands: the version moves on.
        let mut task = get(store, id);
        task.notes = "outra edição".into();
        let version = store.item_version("task", id).unwrap().version;
        store.save_task_checked(&task, Some(version)).unwrap();
    }

    #[test]
    fn the_selection_keeps_only_what_is_still_listed() {
        let mut selected: BTreeSet<i64> = [1, 2, 3].into_iter().collect();
        assert!(!retain_visible(&mut selected, &[1, 2, 3, 4]));
        assert!(retain_visible(&mut selected, &[2, 3, 9]));
        assert_eq!(selected, [2, 3].into_iter().collect());
        assert!(retain_visible(&mut selected, &[]));
        assert!(selected.is_empty());
    }

    #[test]
    fn eligibility_is_decided_per_action() {
        let mut task = Task::standalone();
        task.title = "A".into();
        task.due_date = "2026-11-14".into();
        task.assignee = "Servidor A".into();
        assert_eq!(eligibility(&Change::Conclude, &task, false), Ok(()));
        assert_eq!(
            eligibility(&Change::Conclude, &task, true),
            Err(Reason::Blocked)
        );
        assert_eq!(
            eligibility(&Change::Due("2026-11-14".into()), &task, false),
            Err(Reason::Same)
        );
        assert_eq!(
            eligibility(&Change::Due(String::new()), &task, false),
            Ok(())
        );
        assert_eq!(
            eligibility(&Change::Assignee(" Servidor A ".into()), &task, false),
            Err(Reason::Same)
        );
        assert_eq!(
            eligibility(&Change::Priority("normal".into()), &task, false),
            Err(Reason::Same)
        );
        // A blocked task can still be re-dated, and anything can be deleted.
        assert_eq!(
            eligibility(&Change::Due("2026-12-01".into()), &task, true),
            Ok(())
        );
        assert_eq!(eligibility(&Change::Trash, &task, true), Ok(()));
        task.status = "concluida".into();
        assert_eq!(
            eligibility(&Change::Conclude, &task, false),
            Err(Reason::AlreadyDone)
        );
        assert_eq!(
            eligibility(&Change::Priority("alta".into()), &task, false),
            Ok(())
        );
    }

    #[test]
    fn the_result_line_names_what_was_done_and_what_was_not() {
        let skip = |id, title: &str, reason| Skip {
            id,
            title: title.into(),
            reason,
        };
        let out = Outcome {
            done: 4,
            skipped: vec![skip(1, "Responder o ofício", Reason::Blocked)],
            ..Default::default()
        };
        assert_eq!(
            message(Some(&Change::Conclude), false, &out),
            "4 tarefas concluídas.\n1 não pôde ser concluída: «Responder o ofício» depende de uma tarefa em aberto."
        );
        let out = Outcome {
            done: 1,
            skipped: vec![
                skip(1, "A", Reason::AlreadyDone),
                skip(2, "B", Reason::AlreadyDone),
                skip(3, "C", Reason::AlreadyDone),
                skip(4, "D", Reason::AlreadyDone),
                skip(5, "E", Reason::Blocked),
                skip(6, "F", Reason::Changed),
            ],
            notes: vec!["Nota do sistema.".into()],
            ..Default::default()
        };
        assert_eq!(
            message(Some(&Change::Conclude), false, &out),
            "1 tarefa concluída.\n\
             4 não puderam ser concluídas: «A», «B», «C» e mais 1 já estão concluídas.\n\
             1 não pôde ser concluída: «E» depende de uma tarefa em aberto.\n\
             1 não pôde ser concluída: «F» foi alterada depois da seleção.\n\
             • Nota do sistema."
        );
        let out = Outcome {
            done: 2,
            skipped: vec![skip(1, "A", Reason::Same), skip(2, "B", Reason::Same)],
            ..Default::default()
        };
        assert_eq!(
            message(Some(&Change::Due("2026-11-14".into())), false, &out),
            "2 tarefas com o prazo mudado para 14/11/2026.\n2 não foram alteradas: «A» e «B» já têm esse prazo."
        );
        let out = Outcome {
            done: 1,
            ..Default::default()
        };
        assert_eq!(
            message(Some(&Change::Trash), false, &out),
            "1 tarefa excluída. Ela está na Lixeira (Ajustes ▸ Lixeira)."
        );
        assert_eq!(
            message(Some(&Change::Assignee(String::new())), false, &out),
            "1 tarefa ficou sem responsável."
        );
        assert_eq!(message(None, true, &out), "1 tarefa restaurada da Lixeira.");
        assert_eq!(
            message(Some(&Change::Conclude), false, &Outcome::default()),
            "Nada foi alterado."
        );
    }

    fn with_categories(store: &mut Store, title: &str, uids: &[String]) -> i64 {
        let mut task = Task::standalone();
        task.title = title.into();
        task.categories = uids.to_vec();
        store.save_task(&task).unwrap()
    }

    #[test]
    fn adding_a_category_skips_the_ones_that_have_it_or_are_full() {
        let (_dir, mut store) = store();
        let urgent = store
            .save_category(&crate::categories::Category::new("Urgente", 0))
            .unwrap()
            .uid;
        let full: Vec<String> = (0..10)
            .map(|n| {
                store
                    .save_category(&crate::categories::Category::new(&format!("C{n}"), 0))
                    .unwrap()
                    .uid
            })
            .collect();
        let plain = with_categories(&mut store, "Sem nada", &[]);
        let has = with_categories(&mut store, "Já tem", std::slice::from_ref(&urgent));
        let full_a = with_categories(&mut store, "Cheia A", &full);
        let full_b = with_categories(&mut store, "Cheia B", &full);
        let snap = pick(&store, &[plain, has, full_a, full_b]);
        let change = Change::AddCategory(urgent.clone(), "Urgente".into());
        let out = apply_batch(&mut store, &snap, &change);
        assert_eq!(out.done, 1);
        assert_eq!(get(&store, plain).categories, std::slice::from_ref(&urgent));
        assert_eq!(get(&store, full_a).categories, full);
        assert_eq!(
            message(Some(&change), false, &out),
            "1 tarefa com a categoria «Urgente».\n\
             1 não foi alterada: «Já tem» já tem essa categoria.\n\
             2 tarefas já tinham 10 categorias e ficaram como estavam: «Cheia A» e «Cheia B»."
        );
        // Undo puts the previous list back.
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!(undone.done, 1);
        assert!(get(&store, plain).categories.is_empty());
    }

    #[test]
    fn removing_a_category_touches_only_the_tasks_that_have_it() {
        let (_dir, mut store) = store();
        let a = store
            .save_category(&crate::categories::Category::new("A", 0))
            .unwrap()
            .uid;
        let b = store
            .save_category(&crate::categories::Category::new("B", 0))
            .unwrap()
            .uid;
        let both = with_categories(&mut store, "Duas", &[a.clone(), b.clone()]);
        let only_b = with_categories(&mut store, "Só B", std::slice::from_ref(&b));
        let snap = pick(&store, &[both, only_b]);
        let change = Change::RemoveCategory(a.clone(), "A".into());
        let out = apply_batch(&mut store, &snap, &change);
        assert_eq!(out.done, 1);
        assert_eq!(get(&store, both).categories, std::slice::from_ref(&b));
        assert_eq!(get(&store, only_b).categories, std::slice::from_ref(&b));
        assert_eq!(
            message(Some(&change), false, &out),
            "1 tarefa sem a categoria «A».\n1 não foi alterada: «Só B» não tem essa categoria."
        );
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!(undone.done, 1);
        assert_eq!(get(&store, both).categories, [a, b]);
    }

    #[test]
    fn concluding_skips_what_a_dependency_refuses_and_keeps_going() {
        let (_dir, mut store) = store();
        let free = add(&mut store, "Livre", &[]);
        let done = add(&mut store, "Já feita", &[]);
        store.complete_task(done).unwrap();
        let first = add(&mut store, "Primeira", &[]);
        let second = add(&mut store, "Segunda", &[first]);
        let waiting_for = add(&mut store, "Espera fora", &[]);
        let blocked = add(&mut store, "Depende de fora", &[waiting_for]);
        let snap = pick(&store, &[free, done, second, first, blocked]);
        let out = apply_batch(&mut store, &snap, &Change::Conclude);
        // `second` may come before `first`: it is concluded on a later pass.
        assert_eq!(out.done, 3);
        let reasons: Vec<(i64, &Reason)> = out.skipped.iter().map(|s| (s.id, &s.reason)).collect();
        assert!(reasons.contains(&(done, &Reason::AlreadyDone)));
        assert!(reasons.contains(&(blocked, &Reason::Blocked)));
        assert_eq!(out.skipped.len(), 2);
        for id in [free, first, second] {
            assert_eq!(get(&store, id).status, "concluida");
        }
        assert_eq!(get(&store, blocked).status, "pendente");
        assert_eq!(get(&store, waiting_for).status, "pendente");
    }

    #[test]
    fn a_task_changed_after_the_confirmation_is_refused_not_overwritten() {
        let (_dir, mut store) = store();
        let a = add(&mut store, "A", &[]);
        let b = add(&mut store, "B", &[]);
        let c = add(&mut store, "C", &[]);
        let snap = pick(&store, &[a, b, c]);
        touch(&mut store, b);
        let out = apply_batch(&mut store, &snap, &Change::Due("2026-11-14".into()));
        assert_eq!(out.done, 2);
        assert_eq!(out.skipped.len(), 1);
        assert_eq!(
            (out.skipped[0].id, &out.skipped[0].reason),
            (b, &Reason::Changed)
        );
        assert_eq!(get(&store, a).due_date, "2026-11-14");
        assert_eq!(get(&store, c).due_date, "2026-11-14");
        assert_eq!(get(&store, b).due_date, "");
        assert_eq!(get(&store, b).notes, "outra edição");
    }

    #[test]
    fn priority_and_assignee_apply_to_standalone_tasks_too() {
        let (_dir, mut store) = store();
        store
            .import_capture(&crate::model::sample_capture())
            .unwrap();
        let loose = add(&mut store, "Avulsa", &[]);
        let linked = store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.document_id.is_some())
            .unwrap()
            .id;
        let snap = pick(&store, &[loose, linked]);
        let out = apply_batch(&mut store, &snap, &Change::Priority("urgente".into()));
        assert_eq!((out.done, out.skipped.len()), (2, 0));
        let snap = pick(&store, &[loose, linked]);
        let out = apply_batch(&mut store, &snap, &Change::Priority("urgente".into()));
        assert_eq!((out.done, out.skipped.len()), (0, 2), "nothing to change");
        let snap = pick(&store, &[loose, linked]);
        let out = apply_batch(&mut store, &snap, &Change::Assignee("  Servidor B ".into()));
        assert_eq!(out.done, 2);
        for id in [loose, linked] {
            let task = get(&store, id);
            assert_eq!(task.priority, "urgente");
            assert_eq!(task.assignee, "Servidor B");
        }
        assert_eq!(get(&store, loose).document_id, None);
    }

    #[test]
    fn undo_puts_back_only_what_was_touched_and_skips_what_changed_since() {
        let (_dir, mut store) = store();
        let a = add(&mut store, "A", &[]);
        let b = add(&mut store, "B", &[]);
        let mut task = get(&store, a);
        task.due_date = "2026-11-20".into();
        task.due_source = "Ofício 12".into();
        task.assignee = "Servidor A".into();
        let version = store.item_version("task", a).unwrap().version;
        store.save_task_checked(&task, Some(version)).unwrap();
        let (before_a, before_b) = (get(&store, a), get(&store, b));

        // Due date: the date and its origin go and come back; nothing else.
        let snap = pick(&store, &[a, b]);
        let out = apply_batch(&mut store, &snap, &Change::Due("2026-11-14".into()));
        assert_eq!(out.done, 2);
        assert_eq!(get(&store, a).due_source, "");
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!((undone.done, undone.skipped.len()), (2, 0));
        assert_eq!(get(&store, a), before_a);
        assert_eq!(get(&store, b), before_b);

        // Conclusion: status and completed_at go back to what they were.
        let snap = pick(&store, &[a, b]);
        let out = apply_batch(&mut store, &snap, &Change::Conclude);
        assert_eq!(out.done, 2);
        assert!(get(&store, a).completed_at.is_some());
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!(undone.done, 2);
        assert_eq!(get(&store, a), before_a);

        // One task edited after the batch is left alone, the other returns.
        let snap = pick(&store, &[a, b]);
        let out = apply_batch(&mut store, &snap, &Change::Priority("alta".into()));
        touch(&mut store, a);
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!(undone.done, 1);
        assert_eq!(undone.skipped.len(), 1);
        assert_eq!(undone.skipped[0].reason, Reason::Changed);
        assert_eq!(get(&store, a).priority, "alta", "edited since: kept");
        assert_eq!(get(&store, b).priority, "normal");
        assert!(message(None, false, &undone).contains("alterada depois da ação em lote"));
    }

    #[test]
    fn deleting_sends_to_the_trash_dependents_first_and_can_be_undone() {
        let (_dir, mut store) = store();
        let first = add(&mut store, "Primeira", &[]);
        let second = add(&mut store, "Segunda", &[first]);
        let kept = add(&mut store, "Fica", &[]);
        let needed = add(&mut store, "Precisada", &[]);
        let _needs = add(&mut store, "Precisa", &[needed]);
        // `first` comes before the task that waits for it: a later pass.
        let snap = pick(&store, &[first, second, needed]);
        let out = apply_batch(&mut store, &snap, &Change::Trash);
        assert_eq!(out.done, 2);
        assert_eq!(out.skipped.len(), 1);
        assert_eq!(out.skipped[0].id, needed);
        assert!(matches!(out.skipped[0].reason, Reason::Refused(_)));
        let listed: Vec<i64> = store.list_tasks().unwrap().iter().map(|t| t.id).collect();
        assert!(!listed.contains(&first) && !listed.contains(&second));
        assert!(listed.contains(&kept) && listed.contains(&needed));
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!((undone.done, undone.skipped.len()), (2, 0));
        let listed: Vec<i64> = store.list_tasks().unwrap().iter().map(|t| t.id).collect();
        assert!(listed.contains(&first) && listed.contains(&second));
    }

    #[test]
    fn a_task_gone_before_applying_is_reported() {
        let (_dir, mut store) = store();
        let a = add(&mut store, "A", &[]);
        let b = add(&mut store, "B", &[]);
        let snap = pick(&store, &[a, b]);
        store
            .trash_item(crate::trash::Target {
                kind: crate::trash::Kind::Task,
                id: b,
            })
            .unwrap();
        let out = apply_batch(&mut store, &snap, &Change::Conclude);
        assert_eq!(out.done, 1);
        assert_eq!(
            (out.skipped[0].id, &out.skipped[0].reason),
            (b, &Reason::Missing)
        );
    }

    #[test]
    fn selection_mode_follows_the_form_guards() {
        let mut panel = TaskPanel::default();
        let mut open = Task::new(1);
        open.id = 10;
        assert!(panel.focus_task(&open));
        // A clean form is closed by entering the mode.
        assert!(panel.start_selection());
        assert!(panel.draft.is_none() && panel.selecting);
        panel.selected.insert(10);
        // Esc leaves the mode and forgets the selection.
        assert!(panel.key_escape());
        assert!(!panel.selecting && panel.selected.is_empty());
        assert!(!panel.key_escape(), "nothing left for Esc");
        // Unsaved edits, or a request waiting for the app, refuse it.
        assert!(panel.focus_task(&open));
        panel.draft.as_mut().unwrap().notes = "sem salvar".into();
        assert!(!panel.start_selection());
        panel.discard_draft();
        panel.close_form();
        panel.blocked = Some(Intent::New(None));
        assert!(!panel.start_selection());
        panel.blocked = None;
        // Opening or creating a task leaves the mode.
        assert!(panel.start_selection());
        assert!(panel.start_new(None));
        assert!(!panel.selecting);
        panel.close_form();
        assert!(panel.start_selection());
        panel.selected.insert(1);
        panel.toggle_selected(2);
        assert_eq!(panel.selected.len(), 2);
        assert!(panel.focus_task(&open));
        assert!(!panel.selecting && panel.selected.is_empty());
    }
}

#[cfg(test)]
mod batch_review_tests {
    use super::batch::*;
    use super::*;

    fn store() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("batch2.sqlite3")).unwrap();
        (dir, store)
    }

    fn add(store: &mut Store, title: &str) -> i64 {
        let mut task = Task::standalone();
        task.title = title.into();
        store.save_task(&task).unwrap()
    }

    fn get(store: &Store, id: i64) -> Task {
        store
            .list_tasks()
            .unwrap()
            .into_iter()
            .find(|t| t.id == id)
            .unwrap()
    }

    fn pick(store: &Store, ids: &[i64]) -> Snapshot {
        snapshot(
            store,
            &ids.iter().copied().collect(),
            &store.list_tasks().unwrap(),
        )
    }

    fn touch(store: &mut Store, id: i64) {
        let mut task = get(store, id);
        task.notes = "outra edição".into();
        let version = store.item_version("task", id).unwrap().version;
        store.save_task_checked(&task, Some(version)).unwrap();
    }

    fn capture(number: &str, text: &str) -> crate::model::Capture {
        let mut c = crate::model::sample_capture();
        c.document_number = number.into();
        c.source_url = format!(
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc/exibir?sigla={}-A",
            number.replace('/', "%2F")
        );
        c.title = format!("Documento {number}");
        c.text = text.into();
        c
    }

    #[test]
    fn a_selected_task_concluded_by_the_cascade_of_the_batch_is_done_and_undone() {
        let (_dir, mut store) = store();
        let parent = store
            .import_capture(&capture("ORG-DIC-2026/97546", "Processo principal."))
            .unwrap();
        let child = store
            .import_capture(&capture(
                "ORG-DES-2026/39019",
                "| Juntada | Juntado ao documento: ORG-DIC-2026/97546-A |",
            ))
            .unwrap();
        let of = |store: &Store, document: i64| {
            store
                .list_tasks()
                .unwrap()
                .into_iter()
                .find(|t| t.document_id == Some(document))
                .unwrap()
                .id
        };
        let (p, c) = (
            of(&store, parent.document_id),
            of(&store, child.document_id),
        );
        let before_child = get(&store, c);
        // The parent first: concluding it concludes the child by itself.
        let snap = pick(&store, &[p, c]);
        let out = apply_batch(&mut store, &snap, &Change::Conclude);
        assert_eq!(
            out.done,
            2,
            "{:?}",
            out.skipped.iter().map(|s| &s.reason).collect::<Vec<_>>()
        );
        assert!(out.skipped.is_empty());
        assert_eq!(get(&store, p).status, "concluida");
        assert_eq!(get(&store, c).status, "concluida");
        assert_eq!(out.undo.iter().filter(|u| u.id == c).count(), 1);
        // The undo reopens both, the child as it was before.
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!((undone.done, undone.skipped.len()), (2, 0));
        assert_eq!(get(&store, p).status, "pendente");
        assert_eq!(get(&store, c), before_child);
    }

    #[test]
    fn a_write_after_the_version_was_confirmed_is_never_adopted() {
        let (_dir, mut store) = store();
        let a = add(&mut store, "A");
        let b = add(&mut store, "B");
        let expected_a = store.item_version("task", a).unwrap().version;
        let expected_b = store.item_version("task", b).unwrap().version;
        let (task_a, task_b) = (get(&store, a), get(&store, b));
        touch(&mut store, a);
        touch(&mut store, b);
        // A task read before a late write (as a retry pass would hold it).
        for change in [
            Change::Conclude,
            Change::Priority("alta".into()),
            Change::Trash,
        ] {
            let result = apply_one(&mut store, &task_a, expected_a, false, &change);
            assert_eq!(result.err(), Some(Reason::Changed), "{change:?}");
        }
        assert_eq!(get(&store, a).status, "pendente");
        assert_eq!(get(&store, a).priority, "normal");
        assert_eq!(
            get(&store, a).notes,
            "outra edição",
            "the late edit is kept"
        );
        // Deleting too: still listed, nothing in the Lixeira.
        assert!(store.list_tasks().unwrap().iter().any(|t| t.id == a));
        // With the version that was confirmed and still current it goes.
        let current = store.item_version("task", b).unwrap().version;
        assert_ne!(current, expected_b);
        let fresh_b = get(&store, b);
        assert!(apply_one(&mut store, &fresh_b, current, false, &Change::Trash).is_ok());
        let _ = task_b;
    }

    #[test]
    fn undo_waits_for_a_clean_form_and_deleting_waits_for_the_job() {
        let (_dir, mut store) = store();
        let a = add(&mut store, "A");
        let b = add(&mut store, "B");
        let mut panel = TaskPanel::default();
        let snap = pick(&store, &[a, b]);
        panel.run_batch(&mut store, &snap, Change::Priority("alta".into()));
        assert!(panel.batch_undo.is_some());
        // An open form with unsaved edits: the undo stays and says why.
        let open = get(&store, a);
        assert!(panel.focus_task(&open));
        panel.draft.as_mut().unwrap().notes = "sem salvar".into();
        panel.run_undo(&mut store);
        assert!(panel.batch_undo.is_some(), "kept");
        assert_eq!(
            panel.message,
            "Salve ou cancele a tarefa aberta antes de desfazer."
        );
        assert_eq!(get(&store, b).priority, "alta");
        panel.discard_draft();
        panel.close_form();
        panel.run_undo(&mut store);
        assert!(panel.batch_undo.is_none());
        assert_eq!(get(&store, b).priority, "normal");
        // Deleting while a job runs: nothing is deleted, the question stays.
        panel.set_busy(true);
        let snap = pick(&store, &[a, b]);
        panel.run_batch(&mut store, &snap, Change::Trash);
        assert_eq!(store.list_tasks().unwrap().len(), 2);
        assert!(panel.batch_ask.is_some());
        panel.set_busy(false);
        let ask = panel.batch_ask.take().unwrap();
        panel.run_batch(&mut store, &ask.snapshot, Change::Trash);
        assert_eq!(store.list_tasks().unwrap().len(), 0);
    }
}

#[cfg(test)]
mod proposal_tests {
    use super::*;

    fn proposal() -> TaskProposal {
        TaskProposal {
            id: "p1".into(),
            action: "responder".into(),
            title: "  Responder ao ofício dentro do prazo ".into(),
            priority: "alta".into(),
            reason: "O ofício pede resposta.".into(),
            facts: vec!["f1".into()],
            due_fact: Some("f1".into()),
            due_date: Some("2031-02-20".into()),
            due_source: "a resposta deve chegar até 20/02/2031".into(),
            remark: "Prazo citado sem data: “até o fim da próxima semana”".into(),
        }
    }

    #[test]
    fn the_task_carries_the_proposal_and_leaves_the_person_empty() {
        let task = task_from_proposal(7, &proposal());
        assert_eq!(task.id, 0, "never saved by the builder");
        assert_eq!(task.document_id, Some(7));
        assert_eq!(task.title, "Responder ao ofício dentro do prazo");
        assert_eq!(task.action, "responder");
        assert_eq!(task.priority, "alta");
        assert_eq!(task.due_date, "2031-02-20");
        assert_eq!(task.due_source, "a resposta deve chegar até 20/02/2031");
        assert_eq!(
            task.notes,
            "Proposta da IA para revisão.\nMotivo: O ofício pede resposta."
        );
        assert_eq!(task.proposal_id, "p1");
        assert!(task.assignee.is_empty());
        assert_eq!(task.status, "pendente");
        assert!(task.reminder_date.is_empty() && task.dependencies.is_empty());
    }

    #[test]
    fn without_a_checked_date_there_is_no_deadline_and_no_source() {
        let mut given = proposal();
        given.due_fact = None;
        given.due_date = None;
        given.due_source = String::new();
        given.reason = "  ".into();
        let task = task_from_proposal(7, &given);
        assert!(task.due_date.is_empty() && task.due_source.is_empty());
        assert_eq!(task.notes, "Proposta da IA para revisão.");
        // The remark is the program's own line, never copied into the record.
        assert!(!task.notes.contains("Prazo citado"));
    }

    #[test]
    fn a_prepared_proposal_is_unsaved_work_and_resets_the_view_like_a_new_task() {
        let mut panel = TaskPanel {
            query: "algo".into(),
            base_version: Some(4),
            ..Default::default()
        };
        assert!(!panel.dirty());
        assert!(panel.prepare_proposal(7, &proposal()));
        assert!(panel.dirty(), "leaving must ask");
        assert_eq!(panel.base_version, None);
        assert!(panel.query.is_empty());
        let draft = panel.draft.as_ref().unwrap();
        assert_eq!(draft.proposal_id, "p1");
        // A second one is refused while this one is open.
        assert!(!panel.prepare_proposal(7, &proposal()));
    }
}

#[cfg(test)]
mod view_cache_tests {
    use super::*;
    use crate::storage::Store;

    fn titled(document: Option<i64>, title: &str, due: &str) -> Task {
        let mut task = match document {
            Some(id) => Task::new(id),
            None => Task::standalone(),
        };
        task.title = title.to_owned();
        task.action = "responder".into();
        task.due_date = due.to_owned();
        task
    }

    fn listed(panel: &TaskPanel) -> Vec<String> {
        let derived = panel.derived.as_ref().unwrap();
        derived
            .visible
            .iter()
            .map(|&i| panel.data.tasks[i].title.clone())
            .collect()
    }

    #[test]
    fn the_screen_reads_the_library_again_only_when_it_changed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks-cache.sqlite3");
        let mut store = Store::open(&path).unwrap();
        let mut panel = TaskPanel::default();
        panel.ensure_view(&store);
        let before = panel.data.tasks.len();
        assert!(panel.loaded_stamp.is_some());

        // Nothing changed: the loaded data and the view are the ones in hand.
        panel.data.attachment_counts.insert(-1, 7);
        panel.derived.as_mut().unwrap().counts = [9; 4];
        panel.ensure_view(&store);
        assert_eq!(panel.data.attachment_counts.get(&-1), Some(&7));
        assert_eq!(panel.derived.as_ref().unwrap().counts, [9; 4]);

        // A save here (the screen's own).
        store.save_task(&titled(None, "Daqui", "")).unwrap();
        panel.ensure_view(&store);
        assert_eq!(panel.data.tasks.len(), before + 1);
        assert!(!panel.data.attachment_counts.contains_key(&-1));
        assert_ne!(panel.derived.as_ref().unwrap().counts, [9; 4]);
        assert!(listed(&panel).contains(&"Daqui".to_owned()));

        // A commit of another connection (the team server, a sync).
        panel.data.attachment_counts.insert(-1, 7);
        let mut other = Store::open(&path).unwrap();
        other.save_task(&titled(None, "De lá", "")).unwrap();
        panel.ensure_view(&store);
        assert_eq!(panel.data.tasks.len(), before + 2);
        assert!(!panel.data.attachment_counts.contains_key(&-1));
        assert!(listed(&panel).contains(&"De lá".to_owned()));
    }

    #[test]
    fn the_search_text_and_the_listed_tasks_follow_the_library_the_controls_and_the_day() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tasks-search.sqlite3");
        let mut store = Store::open(&path).unwrap();
        store
            .save_task(&titled(None, "Renovar o certificado", "2026-11-01"))
            .unwrap();
        store
            .save_task(&titled(None, "Outra coisa", "2026-12-01"))
            .unwrap();
        let mut panel = TaskPanel {
            query: "  CERTIFICADO ".into(),
            ..Default::default()
        };
        panel.ensure_view(&store);
        assert_eq!(listed(&panel), vec!["Renovar o certificado".to_owned()]);
        assert!(panel.data.haystacks.is_some());

        // A task saved afterwards that the search matches: the search text of
        // the load before is not reused.
        store
            .save_task(&titled(None, "Certificado digital", ""))
            .unwrap();
        panel.ensure_view(&store);
        let mut found = listed(&panel);
        found.sort();
        assert_eq!(
            found,
            vec![
                "Certificado digital".to_owned(),
                "Renovar o certificado".to_owned()
            ]
        );

        // The text that is searched changes with the controls...
        panel.query = "outra".into();
        panel.ensure_view(&store);
        assert_eq!(listed(&panel), vec!["Outra coisa".to_owned()]);
        panel.query.clear();
        panel.view = 4;
        panel.ensure_view(&store);
        assert!(panel.derived.as_ref().unwrap().key.view == 4);

        // ...and with the day: the same library, a day on which the first
        // task is not late (and a day on which it is).
        let stamp = panel.loaded_stamp;
        let key = |today: &str| ViewKey {
            stamp,
            view: 4,
            query: String::new(),
            show_done: false,
            document: None,
            categories: Default::default(),
            project: Default::default(),
            attrs: Default::default(),
            unplanned_only: false,
            sort: 0,
            today: today.to_owned(),
        };
        let day = |text: &str| chrono::NaiveDate::parse_from_str(text, "%Y-%m-%d").unwrap();

        let late = panel.derive(key("2026-11-20"), day("2026-11-20"));
        let early = panel.derive(key("2026-10-01"), day("2026-10-01"));
        assert_eq!(late.counts[3], 1);
        assert_eq!(early.counts[3], 0);
        assert_eq!(late.visible.len(), 1);
        assert!(early.visible.is_empty());
        assert_ne!(late.key, early.key);
    }
}

/// Review 4 of the fixes of the real test (0.52.0): what the store stamps
/// when it saves a task, the undo of a batch and the change of document,
/// against what the form or the batch read. Red at c1320d3.
#[cfg(test)]
mod rev5_tests {
    use super::batch::*;
    use super::*;
    use crate::tarefa_tests::{get, pair, sync};

    fn later() {
        std::thread::sleep(std::time::Duration::from_millis(30));
    }

    fn local() -> (tempfile::TempDir, Store) {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(&dir.path().join("rev5.sqlite3")).unwrap();
        (dir, store)
    }

    fn add(store: &mut Store, title: &str) -> i64 {
        let mut task = Task::standalone();
        task.title = title.into();
        store.save_task(&task).unwrap()
    }

    fn version(store: &Store, id: i64) -> i64 {
        store.item_version("task", id).unwrap().version
    }

    fn set_version(store: &Store, id: i64, version: i64) {
        store
            .conn
            .execute(
                "UPDATE item_versions SET version=?1 WHERE kind='task' AND item_id=?2",
                rusqlite::params![version, id],
            )
            .unwrap();
    }

    /// Another computer saved the task with `edit` and the exchange left it
    /// on the number the batch or the form holds.
    fn changed_there_on_the_same_number(store: &mut Store, id: i64, edit: impl Fn(&mut Task)) {
        let held = version(store, id);
        let mut there = get(store, id);
        edit(&mut there);
        store.save_task_checked(&there, Some(held)).unwrap();
        set_version(store, id, held);
    }

    /// Finding 1, the field: "Concluída" chosen in the form and saved, a
    /// plain exchange, then another edit. Nobody else touched the task.
    #[test]
    fn rev5_concluded_in_the_form_an_exchange_and_another_save() {
        let mut p = pair();
        let id = p.task;
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&p.a, id), &p.a));
        panel.draft.as_mut().unwrap().status = "concluida".into();
        panel.save_draft(&mut p.a).unwrap();
        let stamped = get(&p.a, id).completed_at;
        assert!(stamped.is_some());
        later();
        sync(&mut p.a);
        assert_eq!(
            get(&p.a, id).completed_at,
            stamped,
            "the replay keeps the moment the store stamped"
        );
        panel.set_draft_title("depois");
        panel
            .save_draft(&mut p.a)
            .expect("nobody else edited the task");
        assert_eq!(get(&p.a, id).title, "depois");
        // Every computer has the same moment.
        sync(&mut p.a);
        sync(&mut p.b);
        assert_eq!(get(&p.b, id).completed_at, stamped);
        assert_eq!(get(&p.b, id).title, "depois");
    }

    /// Finding 1, the button: "Concluir" in the ficha, a plain exchange,
    /// then an edit of the open form.
    #[test]
    fn rev5_concluded_by_the_button_an_exchange_and_a_save() {
        let mut p = pair();
        let id = p.task;
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&p.a, id), &p.a));
        panel.apply_status_change(&mut p.a, id, true).unwrap();
        let stamped = get(&p.a, id).completed_at;
        later();
        sync(&mut p.a);
        assert_eq!(get(&p.a, id).completed_at, stamped);
        panel.set_draft_title("depois");
        panel
            .save_draft(&mut p.a)
            .expect("nobody else edited the task");
        assert_eq!(get(&p.a, id).title, "depois");
        assert_eq!(get(&p.a, id).status, "concluida");
    }

    /// The moment of a conclusion moved and nothing else (a change queued
    /// by an older Ponte, without the moment, replayed): no conflict, and
    /// the save keeps the moment saved now. A reopening elsewhere still is
    /// a conflict.
    #[test]
    fn rev5_only_the_moment_of_the_conclusion_moved() {
        let (_dir, mut store) = local();
        let mut task = Task::standalone();
        task.title = "Concluída".into();
        task.status = "concluida".into();
        let id = store.save_task(&task).unwrap();
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&store, id), &store));
        changed_there_on_the_same_number(&mut store, id, |t| {
            t.completed_at = Some("2026-01-02T03:04:05+00:00".into())
        });
        panel.set_draft_title("revisada");
        panel.save_draft(&mut store).expect("only the stamp moved");
        let now = get(&store, id);
        assert_eq!(now.title, "revisada");
        assert_eq!(
            now.completed_at.as_deref(),
            Some("2026-01-02T03:04:05+00:00"),
            "the moment saved now is kept"
        );
        changed_there_on_the_same_number(&mut store, id, |t| t.status = "pendente".into());
        panel.set_draft_title("de novo");
        assert!(panel.save_draft(&mut store).is_err(), "a real change");
        assert_eq!(get(&store, id).status, "pendente");
    }

    /// Finding 3: the undo of a batch writes only over the task the batch
    /// left. Changed elsewhere on the same number: refused and kept; only
    /// the version moved: undone.
    #[test]
    fn rev5_the_undo_of_a_batch_never_writes_over_another_edit() {
        let (_dir, mut store) = local();
        let a = add(&mut store, "A");
        let b = add(&mut store, "B");
        let snap = snapshot(
            &store,
            &[a, b].into_iter().collect(),
            &store.list_tasks().unwrap(),
        );
        let out = apply_batch(&mut store, &snap, &Change::Priority("alta".into()));
        assert_eq!(out.done, 2);
        changed_there_on_the_same_number(&mut store, a, |t| t.priority = "urgente".into());
        // b: saved again with the same content, the version moved.
        let same = get(&store, b);
        store
            .save_task_checked(&same, Some(version(&store, b)))
            .unwrap();
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!((undone.done, undone.skipped.len()), (1, 1));
        assert_eq!(undone.skipped[0].id, a);
        assert_eq!(undone.skipped[0].reason, Reason::Changed);
        assert_eq!(get(&store, a).priority, "urgente", "the other edit stays");
        assert_eq!(get(&store, b).priority, "normal", "only the version moved");
    }

    fn capture(number: &str, text: &str) -> crate::model::Capture {
        let mut c = crate::model::sample_capture();
        c.document_number = number.into();
        c.source_url = format!(
            "https://www.sigadoc.mt.gov.br/sigaex/app/expediente/doc/exibir?sigla={}-A",
            number.replace('/', "%2F")
        );
        c.title = format!("Documento {number}");
        c.text = text.into();
        c
    }

    /// Finding 3: a task concluded by the cascade of the batch was put back
    /// whole; changed elsewhere on the same number, it is now left alone.
    #[test]
    fn rev5_the_undo_of_a_cascade_never_writes_over_another_edit() {
        let (_dir, mut store) = local();
        let parent = store
            .import_capture(&capture("ORG-DIC-2026/97546", "Processo principal."))
            .unwrap();
        let child = store
            .import_capture(&capture(
                "ORG-DES-2026/39019",
                "| Juntada | Juntado ao documento: ORG-DIC-2026/97546-A |",
            ))
            .unwrap();
        let of = |store: &Store, document: i64| {
            store
                .list_tasks()
                .unwrap()
                .into_iter()
                .find(|t| t.document_id == Some(document))
                .unwrap()
                .id
        };
        let (p, c) = (
            of(&store, parent.document_id),
            of(&store, child.document_id),
        );
        let snap = snapshot(
            &store,
            &[p].into_iter().collect(),
            &store.list_tasks().unwrap(),
        );
        let out = apply_batch(&mut store, &snap, &Change::Conclude);
        assert_eq!(get(&store, c).status, "concluida", "by the cascade");
        assert!(out.undo.iter().any(|u| u.id == c));
        changed_there_on_the_same_number(&mut store, c, |t| t.notes = "nota de lá".into());
        let undone = undo_batch(&mut store, &out.undo);
        assert_eq!(undone.done, 1);
        assert_eq!(undone.skipped.len(), 1);
        assert_eq!(undone.skipped[0].id, c);
        assert_eq!(get(&store, c).notes, "nota de lá", "the other edit stays");
        assert_eq!(get(&store, c).status, "concluida");
        assert_eq!(get(&store, p).status, "pendente");
    }

    /// Finding 3: changing the document of the open task went by the number
    /// alone, refused when only the version moved. Now: only the version
    /// moved, it goes through; another content, refused and the ficha
    /// shows the task as saved now.
    #[test]
    fn rev5_the_change_of_document_follows_the_content_not_the_number() {
        let (_dir, mut store) = local();
        let document = store
            .import_capture(&crate::model::sample_capture())
            .unwrap()
            .document_id;
        let id = add(&mut store, "Pedir a sala");
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&store, id), &store));
        let same = get(&store, id);
        store
            .save_task_checked(&same, Some(version(&store, id)))
            .unwrap();
        panel.apply_relink(&mut store, id, Some(document), Some("SEFAZ".into()));
        assert_eq!(
            panel.message, "Tarefa vinculada a SEFAZ.",
            "{}",
            panel.message
        );
        assert_eq!(get(&store, id).document_id, Some(document));

        changed_there_on_the_same_number(&mut store, id, |t| t.notes = "de lá".into());
        panel.apply_relink(&mut store, id, None, None);
        assert_eq!(get(&store, id).document_id, Some(document), "refused");
        assert!(panel.message.contains("alterada"), "{}", panel.message);
        assert_eq!(panel.draft.as_ref().unwrap().notes, "de lá");
        assert!(!panel.dirty());
        panel.apply_relink(&mut store, id, None, None);
        assert_eq!(get(&store, id).document_id, None, "on the task shown now");
    }

    /// Finding 4: a category of the task deleted while the form is open is
    /// said as such, not as an edit on another computer.
    #[test]
    fn rev5_a_deleted_category_is_said_as_deleted() {
        let (_dir, mut store) = local();
        let category = store
            .save_category(&crate::categories::Category::new("Urgências", 1))
            .unwrap();
        let mut task = Task::standalone();
        task.title = "Com categoria".into();
        task.categories = vec![category.uid.clone()];
        let id = store.save_task(&task).unwrap();
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&store, id), &store));
        crate::f6b_tests::delete_for_good(&mut store, crate::trash::Kind::Category, &category.uid);
        panel.set_draft_title("revisada");
        let error = panel.save_draft(&mut store).unwrap_err();
        assert!(error.contains("categoria"), "{error}");
        assert!(error.contains("apagada"), "{error}");
        assert!(!error.contains("outro computador"), "{error}");
        assert!(panel.merge_conflict());
        panel.save_draft(&mut store).expect("joined");
        let now = get(&store, id);
        assert_eq!(now.title, "revisada");
        assert!(now.categories.is_empty());
    }

    /// The same for the project of the task.
    #[test]
    fn rev5_a_deleted_project_is_said_as_deleted() {
        let (_dir, mut store) = local();
        let project = store
            .save_project(&crate::projects::Project::new("Projeto X"))
            .unwrap();
        let mut task = Task::standalone();
        task.title = "Com projeto".into();
        task.project_uid = project.uid.clone();
        let id = store.save_task(&task).unwrap();
        let mut panel = TaskPanel::default();
        assert!(panel.open_task(&get(&store, id), &store));
        crate::f6b_tests::delete_for_good(&mut store, crate::trash::Kind::Project, &project.uid);
        panel.set_draft_title("revisada");
        let error = panel.save_draft(&mut store).unwrap_err();
        assert!(error.contains("projeto"), "{error}");
        assert!(error.contains("apagado"), "{error}");
        assert!(!error.contains("outro computador"), "{error}");
    }
}

/// Review B5 (§6.1): a task whose project is in the Lixeira keeps it, and its
/// row says "Projeto na Lixeira".
#[cfg(test)]
mod f6d_tests {
    use super::*;

    #[test]
    fn f6d_a_task_row_says_its_project_is_in_the_lixeira() {
        let mut task = Task::standalone();
        task.id = 1;
        task.title = "Pedir orçamento".into();
        task.project_uid = "p1".into();
        let tasks = vec![task.clone()];
        let deps = crate::tasks::Dependencies::new(&tasks);
        let counts = std::collections::BTreeMap::new();
        let selected = BTreeSet::new();
        let in_trash: BTreeSet<String> = ["p1".to_owned()].into();
        let env = ListEnv {
            tasks: &tasks,
            documents: &[],
            deps: &deps,
            attachment_counts: &counts,
            focus_before: &[],
            focus_after: &[],
            today: "2026-12-06",
            editing: None,
            editing_dirty: false,
            selecting: false,
            selected: &selected,
            categories: &[],
            projects: &[],
            projects_in_trash: &in_trash,
        };
        let mut out = RowOut::default();
        let text =
            crate::widgets::painted(|ui| task_row(ui, &env, &task, true, true, false, &mut out));
        assert!(text.contains("Projeto na Lixeira"), "{text}");
        let none = BTreeSet::new();
        let env = ListEnv {
            projects_in_trash: &none,
            ..env
        };
        let text =
            crate::widgets::painted(|ui| task_row(ui, &env, &task, true, true, false, &mut out));
        assert!(!text.contains("Projeto na Lixeira"), "{text}");
    }
}

/// 0.54.1: "Ordenar: Mais recentes" (tests only).
#[cfg(test)]
mod f541_sort_tests {
    use super::*;

    fn numbered(id: i64, due: &str) -> Task {
        let mut t = Task::standalone();
        t.id = id;
        t.title = format!("Tarefa {id}");
        t.due_date = due.into();
        t
    }

    #[test]
    fn tasks_ui_mais_recentes_e_uma_opcao_de_ordem() {
        assert_eq!(SORTS.get(3), Some(&"Mais recentes"));
        assert_eq!(SORTS.len(), 4);
    }

    #[test]
    fn tasks_ui_mais_recentes_poe_primeiro_a_que_entrou_por_ultimo_no_acervo() {
        // O número da linha local, do maior para o menor: a ordem em que as
        // tarefas foram registradas no acervo; o prazo não conta.
        let tasks = [
            numbered(5, "2026-12-01"),
            numbered(9, ""),
            numbered(7, "2026-11-01"),
        ];
        let list: Vec<&Task> = tasks.iter().collect();
        let sorted = sort_tasks(list, 3, &DocumentIndex::new());
        let ids: Vec<i64> = sorted.iter().map(|t| t.id).collect();
        assert_eq!(ids, [9, 7, 5]);
    }
}
