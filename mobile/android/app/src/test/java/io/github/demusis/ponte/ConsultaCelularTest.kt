package io.github.demusis.ponte

import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test

/** N3a2: the library open only for consulting on the phone: the band, the button and what each answer of the core does. */
class ConsultaCelularTest {
    @get:Rule val paparazzi = newPaparazzi()

    private val notice =
        "Não foi possível atualizar o acervo agora (falta espaço). Ele foi aberto só para consulta: " +
            "nada pode ser gravado nem sincronizado até a atualização terminar, e nada foi perdido."

    @Test fun n3a2_phone_consult_notice_and_retry() {
        // The core says the library is only for consulting: the band shows its words.
        assertEquals(notice, ConsultRules.after(consulta = true, aviso = notice, before = ""))
        // Asked again with nothing new to say: the band keeps what it had.
        assertEquals(notice, ConsultRules.after(consulta = true, aviso = "", before = notice))
        // The update worked: the band goes.
        assertEquals("", ConsultRules.after(consulta = false, aviso = "", before = notice))
        assertEquals("Tentar de novo", ConsultRules.RETRY)

        // The band at the top of the main screen, and in Ajustes ▸ Sincronização.
        paparazzi.shot("consulta-hoje") {
            MainShell(Samples.shell, {}, {}, {}, {}, onSearch = {}, consult = ConsultBand(notice, false) {}) {}
        }
        paparazzi.shot("consulta-ajustes", dark = true) {
            SettingsScreen(
                state = SettingsState(consultNotice = notice), onBack = {}, onPickFile = {}, onPassphrase = {},
                onRemember = {}, onForget = {}, onMobile = {}, onLock = {}, onLockDelay = {}, onSecureScreen = {},
                onAddAccount = {}, onEditAccount = {}, onReset = {}, onRetryLibrary = {}
            )
        }
    }
}
