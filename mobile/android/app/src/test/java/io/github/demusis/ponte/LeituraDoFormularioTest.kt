package io.github.demusis.ponte

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * The phone's leftover of 0.52: a task or project screen that compared only the version number gave a
 * false conflict when another device's replay moved the version of a record whose content stayed the
 * same. The core now hands what the screen read ("read") and compares it with what is saved; the screen
 * keeps it, sends it back with the save, and does not flag a conflict for a version that moved alone.
 */
class LeituraDoFormularioTest {
    private fun form(notes: String = "") = TaskForm("Responder ofício", "responder", "normal", "", "", notes)

    private fun task(version: Long, read: String, form: TaskForm = form()) =
        TaskDetail(1, 101, "ORG-OFI-2026/00431", "Pedido", form, false, version, emptyList(), read = read)

    @Test fun aTarefaLidaTrazOQueATelaLeu() {
        val d = JSONObject("""{"id":1,"title":"t","status":"pendente","version":4,"read":"abc"}""").toTaskDetail()
        assertEquals("abc", d.read)
        assertEquals("", JSONObject("""{"id":1,"title":"t","version":4}""").toTaskDetail().read)
    }

    @Test fun soAVersaoAndouMantemODigitadoSemConflito() {
        val draft = TaskRules.start(task(1, "aaa"), 0).let { it.copy(form = it.form.copy(title = "Meu título")) }
        val r = TaskRules.reconcile(draft, task(2, "aaa"), 0)
        assertFalse(r.conflict)
        assertEquals("Meu título", r.form.title)
        assertEquals("the save goes at the current version", 2L, r.baseVersion)
        assertEquals("aaa", r.toSave(1).read)
        assertEquals(2L, r.toSave(1).version)
    }

    @Test fun outroConteudoComDigitadoAvisaOConflito() {
        val draft = TaskRules.start(task(1, "aaa", form("N1")), 0).let { it.copy(form = it.form.copy(title = "Meu título")) }
        val r = TaskRules.reconcile(draft, task(2, "bbb", form("N2")), 0)
        assertTrue(r.conflict)
        assertEquals(1L, r.baseVersion)
        assertEquals("aaa", r.toSave(1).read)
    }

    @Test fun semOQueFoiLidoValeAVersaoComoAntes() {
        val draft = TaskRules.start(task(1, ""), 0).let { it.copy(form = it.form.copy(title = "Meu título")) }
        assertTrue(TaskRules.reconcile(draft, task(2, ""), 0).conflict)
    }

    @Test fun oQueFoiLidoSobreviveAoEstadoSalvo() {
        val d = TaskRules.start(task(7, "lido"), 2).let { it.copy(form = it.form.copy(notes = "outro")) }
        assertEquals("lido", d.baseRead)
        assertEquals(d, TaskDraft.fromList(d.toList()))
        // A state saved by the version before this one (without it) still comes back.
        val old = d.toList().dropLast(1)
        assertEquals(d.copy(baseRead = ""), TaskDraft.fromList(old))
    }

    @Test fun oProjetoLidoTrazOQueATelaLeuEOSalvarDevolve() {
        val p = JSONObject("""{"uid":"u1","name":"Sede","version":3,"read":"xyz"}""").toProject()
        assertEquals("xyz", p.read)
        val form = ProjectForm.of(p).copy(objective = "Levar tudo")
        val save = ProjectRules.saveJson(p.uid, p.version, form, p.read)
        assertEquals("xyz", save.getString("read"))
        assertEquals(3L, save.getLong("version"))
        assertEquals("xyz", ProjectRules.statusJson(p.uid, p.version, ProjectRules.ARCHIVED, p.read).getString("read"))
        // A new project has nothing read.
        assertFalse(ProjectRules.saveJson("", 0, form, "").has("read"))
    }

    // ---- revisão F3.2

    @Test fun f7MoverComTextoDigitadoERecusadoAntes() {
        val draft = TaskRules.start(task(1, "aaa"), 0)
        assertEquals(null, TaskRules.relinkRefusal(draft))
        val typed = draft.copy(form = draft.form.copy(title = "Meu título"))
        assertEquals(TaskRules.SAVE_BEFORE_RELINK, TaskRules.relinkRefusal(typed))
    }

    @Test fun f8SalvarDevolveAVersaoEOQueFoiLido() {
        val saved = JSONObject("""{"id":1,"version":5,"read":"novo"}""").toSaved()
        assertEquals(5L, saved.version)
        assertEquals("novo", saved.read)
        assertEquals("", JSONObject("""{"id":1,"version":5}""").toSaved().read)
    }

    @Test fun f9ProjetoMudadoComTextoDigitadoAvisaENaoRecomeca() {
        // Nothing typed: follows the stored project silently.
        assertEquals("b" to false, ProjectRules.follow(pinned = "a", current = "b", dirty = false))
        // Something typed: keeps the form (pinned stays) and flags the conflict.
        assertEquals("a" to true, ProjectRules.follow(pinned = "a", current = "b", dirty = true))
        // Same content: nothing to do.
        assertEquals("a" to false, ProjectRules.follow(pinned = "a", current = "a", dirty = true))
        val p = ProjectItem(uid = "u", name = "Sede", version = 3, read = "xyz")
        assertEquals("xyz", ProjectRules.mark(p))
        assertEquals("v3", ProjectRules.mark(p.copy(read = "")))
        assertEquals("", ProjectRules.mark(null))
    }
}
