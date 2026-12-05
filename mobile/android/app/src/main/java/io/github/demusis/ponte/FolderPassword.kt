package io.github.demusis.ponte

/**
 * What the core asks when the file picked is a marker (P4q): pick [pointsTo] in Drive, typing the new
 * password of the folder first when [newPassword] (the marker does not open with this phone's).
 */
internal data class PickRequest(val pointsTo: String, val newPassword: Boolean, val message: String)

/**
 * The password change of the folder, on the phone (P4q). The phone never changes the password; it follows a
 * change made on a computer: a new password and the new file `-g<M>`, picked once (Drive grants access per file).
 *
 * The password this phone last synchronized with ("senha da última sincronização") opens only this phone's
 * own files (its pending copies and its guard), never the file of the folder. It lives only in memory, like
 * the password typed in Ajustes, and is never saved.
 */
internal object FolderPassword {
    /** The `code` of the core's answer for a marker. */
    const val CODE = "pick_file"
    const val TITLE = "Arquivo da pasta"
    const val NEW_PASSWORD_LABEL = "Senha nova da pasta"
    const val WITHOUT_PREVIOUS = "Continuar sem ela"
    const val PREVIOUS_TITLE = "Senha anterior da pasta"
    const val PREVIOUS_LABEL = "Senha anterior da pasta"

    /** After the first sync with a new password typed here, while the fingerprint keeps the old one. */
    fun offerRemember(remembered: Boolean, typedNew: String): Boolean = remembered && typedNew.isNotEmpty()

    /** What goes to the core as the previous password: the last one synchronized with, when it is another. */
    fun previous(lastSynced: String, current: String): String = if (lastSynced == current) "" else lastSynced

    /**
     * The last password synchronized with, after a sync that used [used]. It changes only when no pending copy is
     * left that may need the old one ([pendingSettled]); typing passwords never changes it.
     */
    fun afterSync(lastSynced: String, used: String, pendingSettled: Boolean): String =
        if (pendingSettled || lastSynced.isEmpty()) used else lastSynced

    /** A password released from the fingerprint before any sync of this process: the last one, if none is known. */
    fun seeded(lastSynced: String, released: String): String = lastSynced.ifEmpty { released }

    /** The request in the core's answer, or null when it is something else. */
    fun request(code: String, pointsTo: String, newPassword: Boolean, message: String): PickRequest? =
        if (code == CODE && pointsTo.isNotEmpty()) PickRequest(pointsTo, newPassword, message) else null

    fun pickLabel(name: String): String = "Escolher $name"

    /** What the person is told when the file chosen is not the one asked for; null when it is (or unknown). */
    fun wrongPick(expected: String, picked: String): String? =
        if (picked.isEmpty() || picked.equals(expected, ignoreCase = true)) null
        else "O arquivo escolhido é $picked, não $expected. Escolha $expected, na mesma pasta do Drive."
}

/** The core asks to join the folder replacing this phone's library (E1): its words and the token it showed. */
internal data class JoinRequest(val message: String, val token: String)

/** The question of joining the folder, on the phone (E1). */
internal object FolderJoin {
    /** The `code` of the core's answer for the question. */
    const val CODE = "confirm_replace"
    const val TITLE = "Entrar na pasta"
    const val CONFIRM = "Entrar e substituir"

    /** The request in the core's answer, or null when it is something else. */
    fun request(code: String, token: String, message: String): JoinRequest? =
        if (code == CODE && token.isNotEmpty()) JoinRequest(message, token) else null
}

/** The core asked for the password the folder had before (a pending copy of this phone needs it). */
internal data class PreviousRequest(val retry: Boolean) {
    val message: String get() = if (retry) {
        "A senha anterior digitada não abre a cópia guardada neste aparelho. Digite a senha anterior da pasta de novo, ou continue sem ela."
    } else {
        "Uma cópia guardada neste aparelho foi gravada com a senha anterior da pasta (ou está danificada). Digite a senha anterior da pasta para que o trabalho dela entre. " +
            "Com \"${FolderPassword.WITHOUT_PREVIOUS}\", a cópia fica guardada à parte neste aparelho e o trabalho dela não entra."
    }
}

/**
 * What the phone holds about the folder's password between syncs, only in memory (never saved): the last
 * password synchronized with, a previous password typed when the core asked, the one-time "Continuar sem ela",
 * and what the last sync asked the person.
 */
internal class FolderPasswordState {
    @Volatile var lastSynced = ""
    @Volatile var typedPrevious = ""
    @Volatile var withoutPrevious = false
    @Volatile var pickRequest: PickRequest? = null
    @Volatile var previousAsked: PreviousRequest? = null
    @Volatile var joinAsked: JoinRequest? = null
    /** The "sim" to [joinAsked]: the token, sent once by the next sync. */
    @Volatile var joinToken = ""

    /** "Esquecer a senha", "Recomeçar": nothing of the passwords stays. */
    fun forget() {
        lastSynced = ""
        typedPrevious = ""
        withoutPrevious = false
        joinToken = ""
        syncStarted()
    }

    /** A sync starts: what the last one asked is no longer asked. */
    fun syncStarted() {
        pickRequest = null
        previousAsked = null
        joinAsked = null
    }

    fun released(pass: String) {
        lastSynced = FolderPassword.seeded(lastSynced, pass)
    }

    /** "Continuar sem ela", taken by the sync that sends it (a sync that fails does not leave it for a later one). */
    fun takeWithoutPrevious(): Boolean {
        val taken = withoutPrevious
        withoutPrevious = false
        return taken
    }

    /** The token of the "sim", taken by the sync that sends it (a sync that fails does not answer again). */
    fun takeJoinToken(): String {
        val taken = joinToken
        joinToken = ""
        return taken
    }

    /** The last password, sent beside [typedPrevious] (one typed never displaces it). */
    fun previousFor(pass: String): String = FolderPassword.previous(lastSynced, pass)

    /** After a sync that answered: the last password, the typed previous one and the question. */
    fun synced(pass: String, pendingSettled: Boolean, asksPrevious: Boolean) {
        // While something still needs a previous password, the last one is kept: it may be the one.
        if (!asksPrevious) lastSynced = FolderPassword.afterSync(lastSynced, pass, pendingSettled)
        withoutPrevious = false
        previousAsked = if (asksPrevious) PreviousRequest(retry = typedPrevious.isNotEmpty()) else null
        if (!asksPrevious) typedPrevious = ""
    }
}
