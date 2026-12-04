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

/** Review of P4q: the previous password asked for, cleared on forget, the remembered one offered again. */
class SenhaAnteriorTest {
    private val old = "senha-antiga-de-teste"
    private val new = "senha-nova-de-teste"

    @Test fun forgetAndResetClearEverything() {
        val s = FolderPasswordState()
        s.lastSynced = old; s.typedPrevious = old; s.withoutPrevious = true
        s.pickRequest = PickRequest("ponte-sync-g4.ponte", true, "x"); s.previousAsked = PreviousRequest(false)
        s.forget()
        assertEquals("", s.lastSynced); assertEquals("", s.typedPrevious); assertFalse(s.withoutPrevious)
        assertNull(s.pickRequest); assertNull(s.previousAsked)
    }

    @Test fun aSyncStartingClearsOnlyTheQuestions() {
        val s = FolderPasswordState()
        s.lastSynced = old
        s.pickRequest = PickRequest("ponte-sync-g4.ponte", true, "x"); s.previousAsked = PreviousRequest(true)
        s.syncStarted()
        assertNull(s.pickRequest); assertNull(s.previousAsked); assertEquals(old, s.lastSynced)
    }

    @Test fun theTypedPreviousPasswordGoesBesideTheLastOneAndIsAskedAgainWhenItOpensNothing() {
        val s = FolderPasswordState()
        s.lastSynced = new
        assertEquals("", s.previousFor(new))
        // The core asks: nothing typed yet.
        s.synced(new, pendingSettled = false, asksPrevious = true)
        assertEquals(PreviousRequest(retry = false), s.previousAsked)
        s.typedPrevious = "senha-errada"
        // The typed one goes on its own: it never displaces the last one.
        assertEquals("", s.previousFor(new))
        s.synced(new, pendingSettled = false, asksPrevious = true)
        assertEquals(PreviousRequest(retry = true), s.previousAsked)
        s.typedPrevious = old
        s.withoutPrevious = false
        s.synced(new, pendingSettled = true, asksPrevious = false)
        assertNull(s.previousAsked)
        assertEquals("", s.typedPrevious)
    }

    @Test fun continueWithoutItIsForOneSyncOnly() {
        val s = FolderPasswordState()
        s.withoutPrevious = true
        s.synced(new, pendingSettled = true, asksPrevious = false)
        assertFalse(s.withoutPrevious)
    }

    @Test fun aReleasedPasswordSeedsTheLastOne() {
        val s = FolderPasswordState()
        s.released(old)
        assertEquals(old, s.previousFor(new))
    }

    @Test fun theQuestionSaysWhatToTypeAndTheWayOut() {
        assertTrue(PreviousRequest(false).message.contains("Digite a senha anterior da pasta"))
        assertTrue(PreviousRequest(true).message.contains("não abre"))
        assertEquals("Continuar sem ela", FolderPassword.WITHOUT_PREVIOUS)
        assertTrue(FolderPassword.offerRemember(remembered = true, typedNew = new))
        assertFalse(FolderPassword.offerRemember(remembered = false, typedNew = new))
        assertFalse(FolderPassword.offerRemember(remembered = true, typedNew = ""))
    }

    @Test fun aTypedPasswordNeverDisplacesTheLastOne() {
        val s = FolderPasswordState()
        s.lastSynced = old
        s.typedPrevious = "senha-errada"
        assertEquals(old, s.previousFor(new))
    }

    @Test fun whileSomethingStillNeedsThePreviousPasswordTheLastOneIsKept() {
        val s = FolderPasswordState()
        s.lastSynced = old
        s.synced(new, pendingSettled = true, asksPrevious = true)
        assertEquals(old, s.previousFor(new))
    }

    @Test fun continueWithoutItIsTakenByTheCallThatUsesIt() {
        val s = FolderPasswordState()
        s.withoutPrevious = true
        assertTrue(s.takeWithoutPrevious())
        assertFalse(s.withoutPrevious)
        assertFalse(s.takeWithoutPrevious())
    }
}
