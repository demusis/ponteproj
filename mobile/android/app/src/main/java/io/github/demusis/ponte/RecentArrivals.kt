package io.github.demusis.ponte

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import org.json.JSONObject

/** Uma linha de "Alterações recentes": o que chegou de outros aparelhos (P6b), já escrita pelo núcleo. */
internal data class RecentArrival(
    val id: Long,
    /** "document", "task", "project" ou "category". */
    val kind: String,
    val event: String,
    /** A frase pronta: o que é, o que houve, por quem e quando. */
    val text: String,
    /** O número do registro ou da tarefa neste aparelho, quando ainda existe; 0 se não dá para abrir. */
    val openId: Long
)

/** A lista como a tela a mostra; [more] diz que o núcleo tem mais linhas além das lidas. */
internal data class RecentArrivalsState(
    val rows: List<RecentArrival> = emptyList(),
    val more: Boolean = false,
    /** "Ver todas" está ligado. */
    val all: Boolean = false
)

internal fun JSONObject.toRecentArrival() = RecentArrival(
    id = optLong("id"), kind = s("kind"), event = s("event"), text = s("text"), openId = optLong("open_id")
)

/** Regras puras do cartão "Alterações recentes" de Ajustes ▸ Sincronização. */
internal object RecentArrivalsRules {
    const val TITLE = "Alterações recentes"
    const val OPEN = "Abrir"
    const val SEE_ALL = "Ver todas"
    const val SEE_FEWER = "Ver só as últimas 50"
    private const val FEW = 50

    /** A lista só é lida com Ajustes aberto: até 1.001 linhas seladas não se releem a cada gravação. */
    fun shouldRead(settingsOpen: Boolean) = settingsOpen

    /** O botão do rodapé do cartão, ou nulo quando não há o que mostrar. */
    fun footer(state: RecentArrivalsState): String? = when {
        state.all -> SEE_FEWER
        state.more -> SEE_ALL
        else -> null
    }
    private const val MANY = 1000

    fun limit(all: Boolean) = if (all) MANY else FEW

    fun parse(json: JSONObject, all: Boolean = false) = RecentArrivalsState(
        rows = json.optJSONArray("arrivals").objs().map { it.toRecentArrival() },
        more = json.optBoolean("more"),
        all = all
    )

    /** "Abrir" só para registro ou tarefa que ainda existem neste aparelho. */
    fun canOpen(row: RecentArrival) = row.openId > 0 && (row.kind == "document" || row.kind == "task")

    /** O que o leitor de tela diz do botão (várias linhas se parecem). */
    fun openDescription(row: RecentArrival) = "$OPEN: ${row.text}"
}

/** O cartão de Ajustes ▸ Sincronização; sem chegadas, não aparece. */
@Composable
internal fun RecentArrivalsCard(state: RecentArrivalsState, onAll: (Boolean) -> Unit, onOpen: (RecentArrival) -> Unit) {
    if (state.rows.isEmpty()) return
    val c = Ponte.colors
    SectionHeader(RecentArrivalsRules.TITLE)
    FlatBlock {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            for (row in state.rows) {
                Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    Text(row.text, Modifier.weight(1f), fontSize = 14.sp, lineHeight = 20.sp, color = c.text)
                    if (RecentArrivalsRules.canOpen(row)) {
                        TextAction(
                            RecentArrivalsRules.OPEN, { onOpen(row) },
                            Modifier.semantics { contentDescription = RecentArrivalsRules.openDescription(row) }
                        )
                    }
                }
            }
            RecentArrivalsRules.footer(state)?.let { TextAction(it, { onAll(!state.all) }) }
        }
    }
}
