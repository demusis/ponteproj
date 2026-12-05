package io.github.demusis.ponte

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/** P6b: a lista "Alterações recentes" em Ajustes ▸ Sincronização, lida do núcleo. */
class AlteracoesRecentesTest {
    private val answer = JSONObject(
        """{"arrivals":[
            {"id":9,"kind":"document","event":"new","text":"Registro MANUAL-2026/0007 — “Pedido de material” · novo · por Servidor A · 28/11 14:32","open_id":14},
            {"id":8,"kind":"task","event":"changed","text":"Tarefa “Responder ofício” · alterado · por Servidor B","open_id":3},
            {"id":7,"kind":"task","event":"gone","text":"Tarefa “Antiga” · não está mais no acervo","open_id":0},
            {"id":6,"kind":"project","event":"changed","text":"Projeto “Obra” · alterado","open_id":5}
        ],"more":true}"""
    )

    @Test fun aListaVemDoNucleoNaOrdemDele() {
        val state = RecentArrivalsRules.parse(answer)
        assertEquals(listOf(9L, 8L, 7L, 6L), state.rows.map { it.id })
        assertEquals("document", state.rows[0].kind)
        assertEquals(14L, state.rows[0].openId)
        assertTrue(state.rows[0].text.contains("Pedido de material"))
        assertTrue(state.more)
        assertFalse(RecentArrivalsRules.parse(JSONObject("""{"arrivals":[],"more":false}""")).more)
    }

    @Test fun respostaSemCamposNaoQuebra() {
        val state = RecentArrivalsRules.parse(JSONObject("""{}"""))
        assertTrue(state.rows.isEmpty())
        assertFalse(state.more)
        val row = JSONObject("""{"id":1}""").toRecentArrival()
        assertEquals("", row.text)
        assertEquals(0L, row.openId)
    }

    @Test fun abrirSoRegistroOuTarefaQueExistem() {
        val rows = RecentArrivalsRules.parse(answer).rows
        assertEquals(listOf(true, true, false, false), rows.map { RecentArrivalsRules.canOpen(it) })
    }

    @Test fun oBotaoDoRodapeSegueOEstado() {
        val some = RecentArrivalsState(rows = RecentArrivalsRules.parse(answer).rows)
        assertEquals(null, RecentArrivalsRules.footer(some))
        assertEquals("Ver todas", RecentArrivalsRules.footer(some.copy(more = true)))
        assertEquals("Ver só as últimas 50", RecentArrivalsRules.footer(some.copy(more = true, all = true)))
        assertEquals("Ver só as últimas 50", RecentArrivalsRules.footer(some.copy(all = true)))
        assertEquals(50, RecentArrivalsRules.limit(all = false))
        assertEquals(1000, RecentArrivalsRules.limit(all = true))
    }

    @Test fun ajustesSoLeAListaComAjustesAberto() {
        assertTrue(RecentArrivalsRules.shouldRead(settingsOpen = true))
        assertFalse(RecentArrivalsRules.shouldRead(settingsOpen = false))
    }

    @Test fun oLeitorDeTelaDizQualLinhaAbre() {
        val row = RecentArrivalsRules.parse(answer).rows[1]
        assertEquals("Abrir: Tarefa “Responder ofício” · alterado · por Servidor B", RecentArrivalsRules.openDescription(row))
    }
}
