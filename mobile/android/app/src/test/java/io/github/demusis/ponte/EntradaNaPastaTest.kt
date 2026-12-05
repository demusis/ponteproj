package io.github.demusis.ponte

import org.junit.Assert.*
import org.junit.Test

/** E1: a phone that never synchronized, with work waiting, is asked on the screen before joining the folder. */
class EntradaNaPastaTest {
    private val token = """{"de":"folder","lineage":"ORG-0001","destination":3,"revision":41,"content":"abc"}"""

    @Test fun theQuestionWithItsTokenBecomesARequest() {
        assertEquals(JoinRequest("Texto da pergunta", token), FolderJoin.request(FolderJoin.CODE, token, "Texto da pergunta"))
        // Without a token, or another code: no question.
        assertNull(FolderJoin.request(FolderJoin.CODE, "", "Texto da pergunta"))
        assertNull(FolderJoin.request(FolderPassword.CODE, token, "Texto da pergunta"))
    }

    @Test fun theSimGoesOnceWithTheNextSync() {
        val state = FolderPasswordState()
        state.joinToken = token
        assertEquals(token, state.takeJoinToken())
        // A second sync does not answer the same question again.
        assertEquals("", state.takeJoinToken())
    }

    @Test fun aNewSyncForgetsTheQuestionAndForgetForgetsTheSim() {
        val state = FolderPasswordState()
        state.joinAsked = JoinRequest("Texto", token)
        state.syncStarted()
        assertNull(state.joinAsked)
        state.joinToken = token
        state.forget()
        assertEquals("", state.takeJoinToken())
    }

    @Test fun theQuestionIsWordedForThePhone() {
        val core = "[confirmar-substituicao] Este computador ainda não sincronizou com esta pasta e tem 2 documentos e 2 tarefas no acervo. " +
            "Ao sincronizar pela primeira vez, o acervo daqui será substituído pelo da pasta (Pasta “no_backup”, revisão 41, 1.203 documentos, " +
            "gravada em 27/11/2026 18:02); o que só existe aqui deixa de aparecer. Nada foi gravado na pasta nem substituído aqui."
        assertEquals(
            "Este aparelho ainda não sincronizou com este arquivo e tem 2 documentos e 2 tarefas no acervo. " +
                "Ao entrar, o acervo daqui passa a ser o do arquivo (revisão 41, 1.203 documentos, gravada em 27/11/2026 18:02). " +
                "Os registros, tarefas e fotos criados aqui que esperam envio entram nele; o que não puder entrar fica anotado no fim da sincronização. " +
                "Antes, uma cópia do acervo daqui é guardada neste aparelho.",
            PhoneWords.adapt(core)
        )
    }

    @Test fun theFolderThatChangedIsSaidFirst() {
        val core = "[confirmar-substituicao] A cópia da pasta mudou desde a pergunta (era a revisão 41, agora é a 44). Confirme de novo para continuar. " +
            "Este computador ainda não sincronizou com esta pasta e tem 1 documento no acervo. " +
            "Ao sincronizar pela primeira vez, o acervo daqui será substituído pelo da pasta (Pasta “no_backup”, revisão 44, 3 documentos, " +
            "gravada em 27/11/2026 18:10); o que só existe aqui deixa de aparecer."
        assertTrue(
            PhoneWords.adapt(core),
            PhoneWords.adapt(core).startsWith(
                "O arquivo mudou desde a pergunta (era a revisão 41, agora é a 44). Confirme de novo para continuar. " +
                    "Este aparelho ainda não sincronizou com este arquivo e tem 1 documento no acervo. " +
                    "Ao entrar, o acervo daqui passa a ser o do arquivo (revisão 44, 3 documentos, gravada em 27/11/2026 18:10)."
            )
        )
    }
}
