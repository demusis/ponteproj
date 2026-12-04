package io.github.demusis.ponte

import org.junit.Assert.*
import org.junit.Test

/** P4q: the phone follows a password change of the folder made on a computer. */
class TrocaDeSenhaTest {
    private val old = "senha-antiga-de-teste"
    private val new = "senha-nova-de-teste"

    @Test fun thePreviousPasswordIsTheLastOneSynchronizedWith() {
        assertEquals(old, FolderPassword.previous(old, new))
        assertEquals("", FolderPassword.previous(new, new))
        assertEquals("", FolderPassword.previous("", new))
    }

    @Test fun typingPasswordsNeverReplacesIt() {
        // Two wrong passwords typed, each sync failing: the last one synchronized with stays.
        var last = old
        for (typed in listOf("senha-errada-1", "senha-errada-2")) {
            assertEquals(old, FolderPassword.previous(last, typed))
        }
        // A sync that left a pending copy unsettled keeps it too.
        last = FolderPassword.afterSync(last, new, pendingSettled = false)
        assertEquals(old, last)
        // Settled: the new one is the last.
        last = FolderPassword.afterSync(last, new, pendingSettled = true)
        assertEquals(new, last)
        assertEquals("", FolderPassword.previous(last, new))
        // The first sync of the process sets it.
        assertEquals(new, FolderPassword.afterSync("", new, pendingSettled = false))
    }

    @Test fun aReleasedPasswordSeedsOnlyAnEmptyOne() {
        assertEquals(old, FolderPassword.seeded("", old))
        assertEquals(new, FolderPassword.seeded(new, old))
    }

    @Test fun theMarkerAnswerBecomesARequest() {
        val text = "A senha da pasta mudou em outro aparelho. Digite a senha nova e escolha em Ajustes o arquivo ponte-sync-g4.ponte."
        val asked = FolderPassword.request(FolderPassword.CODE, "ponte-sync-g4.ponte", true, text)
        assertEquals(PickRequest("ponte-sync-g4.ponte", true, text), asked)
        assertNull(FolderPassword.request("", "ponte-sync-g4.ponte", true, text))
        assertNull(FolderPassword.request(FolderPassword.CODE, "", true, text))
        assertEquals("Escolher ponte-sync-g4.ponte", FolderPassword.pickLabel("ponte-sync-g4.ponte"))
    }

    @Test fun theFileChosenMustBeTheOneAskedFor() {
        assertNull(FolderPassword.wrongPick("ponte-sync-g4.ponte", "ponte-sync-g4.ponte"))
        assertNull(FolderPassword.wrongPick("ponte-sync-g4.ponte", "PONTE-SYNC-G4.ponte"))
        assertNull(FolderPassword.wrongPick("ponte-sync-g4.ponte", ""))
        assertEquals(
            "O arquivo escolhido é ponte-sync-g3.ponte, não ponte-sync-g4.ponte. Escolha ponte-sync-g4.ponte, na mesma pasta do Drive.",
            FolderPassword.wrongPick("ponte-sync-g4.ponte", "ponte-sync-g3.ponte")
        )
    }
}
