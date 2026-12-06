package io.github.demusis.ponte

import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import org.json.JSONObject
import java.io.File
import java.io.FileNotFoundException
import java.io.InputStream
import java.io.OutputStream
import java.security.KeyStore
import java.security.MessageDigest
import java.security.SecureRandom
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/** A document row shown in the list. noteError is set when the note cannot be read. */
internal data class Doc(
    val id: Long,
    val number: String,
    val title: String,
    val note: String,
    val noteError: String?,
    /** "Ofício", "Papel"… May be empty. */
    val type: String = "",
    /** dd/mm/aaaa, or empty. */
    val date: String = "",
    val origin: String = "",
    /** A record made by hand or by photo (not captured from the SIGADOC). */
    val manual: Boolean = false,
    /** Came from an e-mail message. */
    val email: Boolean = false,
    val emailFrom: String = "",
    /** How many tasks are open. */
    val openTasks: Int = 0,
    /** dd/mm/aaaa of the earliest open due date, or empty. */
    val taskDueLabel: String = "",
    val taskOverdue: Boolean = false,
    val taskDueToday: Boolean = false,
    /** How many attachments. */
    val attachments: Int = 0,
    /** Uids of the categories of the document. */
    val categories: List<String> = emptyList(),
    /** A record created on this phone and not sent yet: its number may still change on a sync. */
    val provisional: Boolean = false
)

/** Raised when the core answers {"ok":false}; [cardId]: the card that keeps a refused file (`target_gone`). */
internal class CoreException(
    message: String, val code: String = "", val cardId: Long = 0L,
    /** With [FolderPassword.CODE]: the file to pick, and whether the new password must be typed first. */
    val pointsTo: String = "", val newPassword: Boolean = false,
    /** With [FolderJoin.CODE]: the token of the question, sent back by the "sim". */
    val token: String = ""
) : PonteException(message)

/** Raised when the Keystore cannot decrypt the stored library key. */
internal class KeyUnavailableException(cause: Throwable?) : Exception("key unavailable", cause)

/**
 * Process-wide owner of the single worker, the "running" flag and the last visible state, so a
 * rotation (new Activity) neither starts a second sync nor loses the result.
 */
internal object SyncRunner {
    private const val PENDING = "pendente.ponte"
    private const val ALIAS = "ponte_master"
    private const val SYNC_FAILED = "Não foi possível sincronizar. Tente de novo; se continuar, avise quem cuida do Ponte."
    private const val OPEN_FAILED =
        "Não foi possível abrir o acervo deste aparelho. Feche e abra o Ponte de bolso; se continuar, avise quem cuida do Ponte."

    private val executor = Executors.newSingleThreadExecutor()
    private val network = Executors.newSingleThreadExecutor()
    private val main = Handler(Looper.getMainLooper())
    val running = AtomicBoolean(false)
    val core = PonteCore()

    @Volatile var ready = false
    @Volatile var keyBroken = false

    /**
     * What the core last said when the library is open only for consulting (its update to the new schema
     * failed): empty otherwise. While it is not empty nothing is downloaded or uploaded, the writes are refused
     * by the core, and the screens show it in a band with "Tentar de novo" ([retryLibrary]).
     */
    @Volatile var consultNotice = ""
    @Volatile var statusText = ""
    @Volatile var statusError = false
    @Volatile var docs: List<Doc> = emptyList()

    /** Kept only while the process lives; never saved in instance state. */
    @Volatile var passphrase = ""

    /**
     * The folder's password change (P4q): the password this phone last synchronized with, a previous one typed,
     * and what the last sync asked; only in memory, never saved.
     */
    val folder = FolderPasswordState()

    /** A password released from the fingerprint or PIN. */
    fun released(pass: String) {
        passphrase = pass
        folder.released(pass)
    }

    /** Set by the visible Activity (onResume) and cleared in onPause. UI thread only. */
    var listener: (() -> Unit)? = null

    fun setStatus(text: String, error: Boolean) {
        statusText = text
        statusError = error
    }

    fun changed() {
        main.post { try { listener?.invoke() } catch (_: Throwable) { } }
    }

    fun pendingFile(ctx: Context) = File(ctx.filesDir, PENDING)

    /** Runs task on the worker if nothing else is running; returns false when ignored. */
    fun submit(fail: String = SYNC_FAILED, task: () -> Unit): Boolean {
        if (!running.compareAndSet(false, true)) return false
        changed()
        executor.execute {
            try {
                task()
            } catch (e: Throwable) {
                setStatus(PhoneWords.explain(e, fail, driveFile = true), true)
            } finally {
                followConsult()
                running.set(false)
                changed()
            }
        }
        return true
    }

    /** Runs work on the shared worker (queued behind any sync) and delivers on the UI thread. */
    fun <T> background(
        work: () -> T, ok: (T) -> Unit, err: (String) -> Unit = {}, fail: String = PhoneWords.GENERIC
    ) {
        executor.execute {
            try {
                val r = work()
                main.post { try { ok(r) } catch (_: Throwable) { } }
            } catch (e: Throwable) {
                val m = PhoneWords.explain(e, fail)
                main.post { try { err(m) } catch (_: Throwable) { } }
            } finally {
                if (followConsult()) changed()
            }
        }
    }

    /**
     * Like [background] but on a separate worker, so slow network calls never block the core.
     * [err] gets a sentence for the person, never the raw exception text.
     */
    fun <T> backgroundNetwork(
        work: () -> T, ok: (T) -> Unit, err: (String) -> Unit = {}, fail: String = PhoneWords.GENERIC
    ) {
        network.execute {
            try {
                val r = work()
                main.post { try { ok(r) } catch (_: Throwable) { } }
            } catch (e: Throwable) {
                val m = PhoneWords.explain(e, fail)
                main.post { try { err(m) } catch (_: Throwable) { } }
            }
        }
    }

    // ------------------------------------------------------------ library open only for consulting

    /** Takes what the core answered about the library; true when it has just become writable. */
    private fun takeConsult(answer: JSONObject): Boolean {
        val before = consultNotice
        consultNotice = ConsultRules.after(
            answer.optBoolean("consulta", false), PhoneWords.adapt(answer.optString("aviso", "")), before
        )
        return before.isNotEmpty() && consultNotice.isEmpty()
    }

    /**
     * After work on the worker: a write made the core try the update again, and it may have worked. Only reads
     * the state, and only while the band is up. True when the band has just gone.
     */
    private fun followConsult(): Boolean {
        if (consultNotice.isEmpty()) return false
        return try {
            val gone = takeConsult(check(core.libraryState()))
            if (gone) refreshDocs()
            gone
        } catch (_: Throwable) {
            false
        }
    }

    /** What the opening could not do while the library was only for consulting. */
    private fun libraryUpdated(ctx: Context) {
        adoptHolidays(ctx)
        refreshDocs()
    }

    /** "Tentar de novo": the update of the library again, now. False when another task is running. */
    fun retryLibrary(ctx: Context): Boolean {
        val app = ctx.applicationContext
        if (running.get()) return false
        return submit(OPEN_FAILED) {
            setStatus("Preparando…", false)
            if (takeConsult(check(core.retryLibraryUpgrade()))) {
                libraryUpdated(app)
                setStatus(ConsultRules.UPDATED, false)
            } else if (consultNotice.isNotEmpty()) {
                setStatus(consultNotice, true)
            } else {
                setStatus("Pronto.", false)
            }
        }
    }

    // ------------------------------------------------------------ init / reset

    /** Preference that keeps the text of [HolidayConfig.toText]. */
    const val HOLIDAYS_KEY = "holidays"

    /**
     * Set once the library has a value for the holidays: this phone then never hands its own copy over again
     * (the hand-over is one-time and only fills a library that has none).
     */
    const val HOLIDAYS_SEEDED_KEY = "holidays_seeded"

    /**
     * Keeps [text], the holidays of the library, as this phone's copy and uses it in the phone's rules. The library
     * has a value, so the hand-over of this phone's own copy is over.
     */
    fun mirrorHolidays(ctx: Context, text: String) {
        val canonical = Holidays.canonical(text)
        val p = prefsOf(ctx)
        val e = p.edit()
        if (p.getString(HOLIDAYS_KEY, null) != canonical) e.putString(HOLIDAYS_KEY, canonical)
        if (!p.getBoolean(HOLIDAYS_SEEDED_KEY, false)) e.putBoolean(HOLIDAYS_SEEDED_KEY, true)
        e.apply()
        Holidays.configure(canonical)
    }

    /**
     * With the core open: takes the holidays of the library or, while this phone has not handed its own copy over
     * and the library has none, offers it (the core only fills a library without a value, never overwrites one).
     * Without a value in the library the phone keeps its own copy.
     */
    fun adoptHolidays(ctx: Context) {
        val p = prefsOf(ctx)
        val own = p.getString(HOLIDAYS_KEY, "") ?: ""
        val seed = if (p.getBoolean(HOLIDAYS_SEEDED_KEY, false)) "" else own
        val r = check(core.adoptHolidays(own, seed))
        if (r.optBoolean("library")) mirrorHolidays(ctx, r.optString("text")) else Holidays.configure(own)
    }

    fun startInit(ctx: Context, reset: Boolean): Boolean {
        val app = ctx.applicationContext
        setStatus("Preparando…", false)
        return submit(OPEN_FAILED) {
            try {
                if (reset) wipeLocalState(app)
                val key = loadOrCreateLibraryKey(app)
                val name = phoneMemberName()
                val opened = check(core.init(app.filesDir.absolutePath, key, name))
                // The holidays are the library's: take them, or (the library has none yet) hand over the
                // copy this phone kept until now.
                adoptHolidays(app)
                ready = true
                keyBroken = false
                val notice = opened.optString("aviso", "")
                consultNotice = if (opened.optBoolean("consulta", false)) PhoneWords.adapt(notice) else ""
                val e = refreshDocs()
                // The library opened only for consulting (its update could not be done now): said here, at
                // every opening of the screen; the next opening tries again.
                when {
                    e != null -> setStatus(e, true)
                    notice.isNotEmpty() -> setStatus(PhoneWords.adapt(notice), true)
                    else -> setStatus("Pronto.", false)
                }
            } catch (e: KeyUnavailableException) {
                keyBroken = true
                setStatus("Não foi possível abrir o acervo deste aparelho.", true)
            }
        }
    }

    private fun wipeLocalState(ctx: Context) {
        for (n in listOf("acervo.sqlite3", "acervo.sqlite3-wal", "acervo.sqlite3-shm", PENDING)) {
            File(ctx.filesDir, n).delete()
        }
        // Outputs staged beside the pending copy belong to the library that is going away too.
        SyncIo.pendingCopies(ctx.filesDir).forEach { it.delete() }
        folder.forget()
        // A share in progress belonged to the data that is going away: its draft and copy are removed too.
        ShareDraftStore(File(ctx.filesDir, ShareDraftStore.DIR)).wipe()
        // The calendar sync remembers events of the old library: forget them and turn it off.
        CalendarSyncRunner.forget(ctx)
        @Suppress("ApplySharedPref") // Persist removal before deleting or replacing the keystore key.
        prefsOf(ctx).edit().remove("key_ct").remove("key_iv")
            // The holidays belonged to the library that is gone: the old copy must not come back as a seed.
            .remove(HOLIDAYS_KEY).remove(HOLIDAYS_SEEDED_KEY).commit()
        Holidays.configure("")
        try {
            val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            if (ks.containsAlias(ALIAS)) ks.deleteEntry(ALIAS)
        } catch (_: Exception) {
        }
    }

    /** Reloads the document list; returns an error message or null on success. */
    fun refreshDocs(): String? {
        return try {
            docs = readDocuments()
            null
        } catch (e: Throwable) {
            docs = emptyList()
            PhoneWords.explain(e, "Não foi possível ler os documentos deste aparelho. Feche e abra o Ponte de bolso.")
        }
    }

    private fun readDocuments(): List<Doc> {
        val arr = check(core.listDocuments()).getJSONArray("documents")
        return (0 until arr.length()).map {
            val d = arr.getJSONObject(it)
            val err = if (d.has("note_error")) PhoneWords.adapt(d.optString("note_error", "Não foi possível ler a nota.")) else null
            Doc(
                d.getLong("id"), d.optString("number"), d.optString("title"), d.optString("note"), err,
                type = d.optString("type"), date = d.optString("date"), origin = d.optString("origin"),
                manual = d.optBoolean("manual"), email = d.optBoolean("email"),
                emailFrom = d.optString("email_from"), openTasks = d.optInt("open_tasks"),
                taskDueLabel = d.optString("task_due_label"), taskOverdue = d.optBoolean("task_overdue"),
                taskDueToday = d.optBoolean("task_due_today"), attachments = d.optInt("attachments"),
                categories = d.optJSONArray("categories").strings(), provisional = d.optBoolean("provisional")
            )
        }
    }

    fun check(json: String): JSONObject {
        val o = JSONObject(json)
        if (!o.optBoolean("ok")) {
            // The one place where the core's texts reach the screen: worded for the phone here.
            // "code" is optional (an older core never sends it): a machine-readable reason next to the text.
            throw CoreException(
                PhoneWords.adapt(o.optString("error", "Não foi possível concluir a operação.")), o.s("code"), o.optLong("card_id"),
                o.s("points_to"), o.optBoolean("new_password", false), o.s("token")
            )
        }
        return o
    }

    // ------------------------------------------------------------ sync

    /** [join]: the token of the "sim" the person gave to the question of joining the folder, for this sync only. */
    fun startSync(ctx: Context, uri: Uri, pass: String, note: Pair<Long, String>?, join: String = ""): Boolean {
        val app = ctx.applicationContext
        setStatus("Sincronizando…", false)
        return submit { runSync(app, uri, pass, note, join) }
    }

    /** Streams the Drive file into [to] (when given) while hashing it; the limit is enforced as it reads. */
    private fun readUri(ctx: Context, uri: Uri, to: File?, limit: Long = SyncIo.MAX_BYTES): SyncIo.Digest =
        (ctx.contentResolver.openInputStream(uri) ?: throw FileNotFoundException()).use { input ->
            if (to == null) SyncIo.copyHash(input, null, limit)
            else to.outputStream().use { out -> SyncIo.copyHash(input, out, limit) }
        }

    private fun writeUri(ctx: Context, uri: Uri, from: File) {
        (ctx.contentResolver.openOutputStream(uri, "wt") ?: throw FileNotFoundException()).use { s ->
            from.inputStream().use { SyncIo.copyHash(it, s, Long.MAX_VALUE) }
            s.flush()
        }
    }

    private fun runSync(ctx: Context, uri: Uri, pass: String, note: Pair<Long, String>?, join: String) {
        // Private working copy of the Drive file (already encrypted with the passphrase):
        // never in the cache folder, never in backups, removed on every path.
        val dir = ctx.noBackupFilesDir
        SyncIo.removeStale(dir)
        val work = File(dir, SyncIo.WORK_PREFIX + System.currentTimeMillis() + SyncIo.WORK_SUFFIX)
        val pending = pendingFile(ctx)
        // Every pending copy kept by earlier exchanges: the pending one and any output
        // staged beside it ("pendente-novo…"). All of them are read again.
        val pendings = SyncIo.pendingCopies(pending.parentFile ?: ctx.filesDir)
        folder.syncStarted()
        SyncIo.withCleanup(listOf(work)) {
            if (!ready) throw CoreException("O acervo ainda não está pronto. Espere um instante e tente de novo.")
            // Open only for consulting: the update is tried again first (also by the exchange in the
            // background). Still so, the Drive file is not even downloaded (the core would refuse after it,
            // and an access error could hide the reason), and the note typed and the pending copies stay.
            if (consultNotice.isNotEmpty() && takeConsult(check(core.retryLibraryIfDue()))) libraryUpdated(ctx)
            if (consultNotice.isNotEmpty()) throw CoreException(consultNotice)
            if (note != null) check(core.saveNote(note.first, note.second))

            // a. copy the Drive file to the working file and remember its hash
            val original = readUri(ctx, uri, work)

            // b. let the core merge; it may rewrite the working file (atomically)
            val r = try {
                check(core.sync(work.absolutePath, pendings.joinToString("\n") { it.absolutePath }, pass,
                    folder.previousFor(pass), folder.typedPrevious, folder.takeWithoutPrevious(), join))
            } catch (e: CoreException) {
                FolderPassword.request(e.code, e.pointsTo, e.newPassword, e.message ?: "")?.let { folder.pickRequest = it }
                FolderJoin.request(e.code, e.token, e.message ?: "")?.let { folder.joinAsked = it }
                throw e
            }
            // Only once no pending copy may still need the previous password (they were rewritten or sent).
            folder.synced(pass, r.optBoolean("pending_settled", false), r.optBoolean("asks_previous", false))
            // What another device saved as holidays is in force here now.
            if (r.has("holidays")) mirrorHolidays(ctx, r.optString("holidays"))
            val summary = r.optString("summary")
            val conflicts = r.optInt("conflicts", 0)
            var message = "Sincronizado: " + PhoneWords.adapt(summary)
            // What was kept aside and where: told whatever happens next (upload errors included).
            val notes = r.optJSONArray("notes")?.let { a -> (0 until a.length()).map { a.optString(it) } }.orEmpty()
            val notesText = PhoneWords.syncNotes(notes)
            var isError = false
            // Each pending copy goes only on the core's word that IT is settled (its content is
            // in the result, equal to it or kept aside); an answer that says nothing about each
            // keeps all of them unless it calls them all settled.
            val unsettled = r.optJSONArray("unsettled")?.let { a -> (0 until a.length()).map { a.optString(it) } }
            val settled = SyncIo.settledPendings(pendings, work.absolutePath, unsettled, r.optBoolean("pending_settled", false))
            // The new output may become the pending copy when that one is settled (or absent).
            val pendingFree = !pending.exists() || pending in settled

            try {
                if (r.optBoolean("written")) {
                    // c. the core has already taken what this phone had to send: the
                    // merged copy must survive whatever happens next, so it is kept
                    // before anything else can fail.
                    // Where it is kept depends on the core's word about the pending
                    // copy: unsettled, that copy may be the only one with some work
                    // and is never replaced (see SyncIo.keepNewOutput).
                    val kept = SyncIo.keepNewOutput(work, pending, pendingFree)
                    // the core says how long the file it wrote is: anything else is not what it meant
                    if (r.has("bytes") && r.optLong("bytes", -1) != work.length()) {
                        throw CoreException("O arquivo de sincronização não ficou completo. Tente sincronizar de novo.")
                    }
                    val want = SyncIo.hashFile(work)
                    // d. one protected upload: written only while the Drive file is still the one
                    // read, then read back. Never a second write: a read-back that differs proves
                    // nothing about who wrote it (a stub of the new format may have arrived), so the
                    // output stays pending for the next synchronization.
                    val upload = SyncIo.uploadOnce(
                        original, want,
                        readNow = { readUri(ctx, uri, null, Long.MAX_VALUE) },
                        write = { writeUri(ctx, uri, work) },
                    )
                    val ok = upload == SyncIo.Upload.DONE
                    if (upload == SyncIo.Upload.CHANGED) {
                        isError = true
                        message = "O arquivo mudou no Drive durante a sincronização. " +
                            "As alterações ficaram guardadas neste aparelho e vão na próxima sincronização."
                    } else {
                        if (ok) {
                            // Each settled pending copy goes; one the core did not settle stays.
                            settled.forEach { it.delete() }
                            if (kept == pending) pending.delete()
                            // Verified on Drive: the staged output is not needed.
                            else kept.delete()
                        } else {
                            isError = true
                            message = "Não foi possível conferir a gravação no Drive. " +
                                "As alterações ficaram guardadas neste aparelho e vão na próxima sincronização."
                        }
                    }
                } else {
                    // f. nothing written although the pending copies were read too: the Drive copy
                    // already holds what each settled one had, so those are no longer needed.
                    settled.forEach { it.delete() }
                }
            } catch (e: Throwable) {
                // What was kept aside is told even when the upload fails.
                if (notesText.isEmpty()) throw e
                throw PonteException(PhoneWords.failureWithNotes(e, SYNC_FAILED, notesText))
            }

            // e. conflicts
            if (conflicts > 0) {
                isError = true
                // The summary already counts them ("2 conflitos de edição para resolver no computador").
                message += "\nA alteração feita no computador e a feita neste aparelho divergiram; confira no computador."
            }

            val listErr = refreshDocs()
            if (listErr != null) {
                isError = true
                message += "\n$listErr"
            }
            if (notesText.isNotEmpty()) {
                isError = true
                message += "\n" + notesText
            }
            setStatus(message, isError)
        }
    }

    // ------------------------------------------------------------ library key (AndroidKeyStore)

    private fun prefsOf(ctx: Context) = ctx.getSharedPreferences("ponte", Context.MODE_PRIVATE)

    /**
     * The library key of an existing library, or null when this phone never made one. For what
     * only reads (the daily notice): it never creates a key, so it never starts a library.
     */
    fun libraryKeyIfPresent(ctx: Context): ByteArray? {
        if (!libraryKeyStored(ctx)) return null
        return loadOrCreateLibraryKey(ctx)
    }

    /** A library key was made on this phone before (reads the preferences only; creates nothing). */
    fun libraryKeyStored(ctx: Context): Boolean {
        val prefs = prefsOf(ctx)
        return prefs.getString("key_ct", null) != null && prefs.getString("key_iv", null) != null
    }

    /** Returns the 32-byte library key, creating it on first run (wrapped by a Keystore AES key). */
    private fun loadOrCreateLibraryKey(ctx: Context): ByteArray {
        val prefs = prefsOf(ctx)
        val stored = prefs.getString("key_ct", null)
        val storedIv = prefs.getString("key_iv", null)
        val ks = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

        if (stored != null && storedIv != null) {
            // Existing key: any failure here means the key cannot be opened (never regenerate).
            try {
                val master = ks.getKey(ALIAS, null) as SecretKey
                val cipher = Cipher.getInstance("AES/GCM/NoPadding")
                cipher.init(
                    Cipher.DECRYPT_MODE, master,
                    GCMParameterSpec(128, Base64.decode(storedIv, Base64.NO_WRAP))
                )
                return cipher.doFinal(Base64.decode(stored, Base64.NO_WRAP))
            } catch (e: Throwable) {
                throw KeyUnavailableException(e)
            }
        }

        if (!ks.containsAlias(ALIAS)) {
            val gen = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
            gen.init(
                KeyGenParameterSpec.Builder(
                    ALIAS,
                    KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
                )
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build()
            )
            gen.generateKey()
        }
        val master = ks.getKey(ALIAS, null) as SecretKey
        // First run: random 32-byte library key, stored encrypted (ciphertext + IV).
        val key = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, master)
        val ct = cipher.doFinal(key)
        val saved = prefs.edit()
            .putString("key_ct", Base64.encodeToString(ct, Base64.NO_WRAP))
            .putString("key_iv", Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .commit() // synchronous: the key must be on disk before the library is created
        if (!saved) throw CoreException("Não foi possível preparar o acervo deste aparelho. Libere espaço no aparelho e tente de novo.")
        return key
    }
}

/**
 * The byte plumbing of a sync, free of Android types so plain JUnit can test it. Everything runs
 * on one fixed 64 KiB buffer: the transport file is never held in the Java heap.
 */
internal object SyncIo {
    /** Same limit as the core (512 MB). */
    const val MAX_BYTES: Long = 512L * 1024 * 1024
    const val WORK_PREFIX = "sync-work-"
    const val WORK_SUFFIX = ".ponte"
    const val TOO_BIG = "O arquivo de sincronização passa de 512 MB e não pode ser aberto."
    private const val BUFFER = 64 * 1024

    /** SHA-256 (lowercase hex) and length of a stream or file. */
    data class Digest(val sha256: String, val length: Long)

    /**
     * Reads [input] to its end, hashing it and copying it to [output] when given. Stops with
     * [CoreException] as soon as more than [limit] bytes have been read (the extra bytes are
     * never written).
     */
    fun copyHash(input: InputStream, output: OutputStream?, limit: Long): Digest {
        val md = MessageDigest.getInstance("SHA-256")
        val buf = ByteArray(BUFFER)
        var total = 0L
        while (true) {
            val n = input.read(buf)
            if (n < 0) break
            if (total + n > limit) throw CoreException(TOO_BIG)
            md.update(buf, 0, n)
            output?.write(buf, 0, n)
            total += n
        }
        output?.flush()
        return Digest(md.digest().joinToString("") { "%02x".format(it) }, total)
    }

    fun hashFile(file: File): Digest =
        file.inputStream().use { copyHash(it, null, Long.MAX_VALUE) }

    /** The Drive copy is the one that was read when both the hash and the length match. */
    fun unchanged(before: Digest, now: Digest): Boolean =
        before.sha256 == now.sha256 && before.length == now.length

    /** How one upload of the merged copy ended. */
    enum class Upload { DONE, CHANGED, NOT_CONFIRMED }

    /**
     * One protected upload: [write] runs only if the Drive file is still [original] (read with
     * [readNow]); then the Drive file must read back as [want]. There is never a second write: what
     * a read-back shows is not proof of what this phone wrote (another device, or the stub of the
     * new format, may be there), so the output stays pending instead.
     */
    fun uploadOnce(original: Digest, want: Digest, readNow: () -> Digest, write: () -> Unit): Upload {
        if (!unchanged(original, readNow())) return Upload.CHANGED
        write()
        return if (unchanged(want, readNow())) Upload.DONE else Upload.NOT_CONFIRMED
    }

    /** Runs [block] and deletes [files] afterwards, whatever happens (success, error, cancellation). */
    fun <T> withCleanup(files: List<File>, block: () -> T): T {
        try {
            return block()
        } finally {
            for (f in files) {
                try { f.delete() } catch (_: Throwable) { }
            }
        }
    }

    /**
     * Working files left by a process that died mid-sync, and the temporary
     * files the core leaves beside them when it dies while writing
     * (`.<name>.tmp-…`). Only the single worker calls this.
     */
    fun removeStale(dir: File) {
        dir.listFiles()?.forEach {
            val name = it.name
            if (isStale(name)) {
                try { it.delete() } catch (_: Throwable) { }
            }
        }
    }

    /**
     * A copy the core kept aside because it held work it could not merge
     * (`<name>-divergente-<hash>.ponte`). It may be the only copy of that work:
     * never swept, whatever name it was derived from.
     */
    const val ARCHIVE_MARK = "-divergente-"

    /** A working file (or the core's temporary file) that nobody owns any more. */
    fun isStale(name: String): Boolean =
        !name.contains(ARCHIVE_MARK) &&
            ((name.startsWith(WORK_PREFIX) && name.endsWith(WORK_SUFFIX)) || name.startsWith("." + WORK_PREFIX))

    /** The pending copy goes only on the core's explicit word that it is settled. */
    fun mayDropPending(coreSaysSettled: Boolean): Boolean = coreSaysSettled

    /** Where the output of an exchange waits when the pending copy must stay as it is. */
    const val STAGED = "pendente-novo.ponte"

    /**
     * Keeps the new output [work] of an exchange until it is on Drive. When the core
     * says the pending copy is settled, the output becomes the pending copy; otherwise
     * the pending copy (which may hold the only copy of some work) is left untouched
     * and the output is staged beside it under another name. Returns where it is.
     */
    fun keepNewOutput(work: File, pending: File, coreSaysSettled: Boolean): File {
        if (!mayDropPending(coreSaysSettled)) {
            // A staged copy that already holds this very output is reused, never staged again.
            val want = hashFile(work)
            pendingCopies(pending.parentFile!!)
                .firstOrNull { it != pending && it.length() == want.length && hashFile(it) == want }
                ?.let { return it }
        }
        val target = if (mayDropPending(coreSaysSettled)) pending else stagedTarget(pending.parentFile!!)
        keep(work, target)
        return target
    }

    /**
     * The pending copies [pendings] the core calls settled, each on its own: those not in its
     * [unsettled] list, unless the working copy [work] itself is (then nothing reached Drive and
     * none is settled). A core that sends no list settles all of them or none ([allSettled]).
     */
    fun settledPendings(pendings: List<File>, work: String, unsettled: List<String>?, allSettled: Boolean): List<File> =
        when {
            unsettled == null -> if (mayDropPending(allSettled)) pendings else emptyList()
            work in unsettled -> emptyList()
            else -> pendings.filter { it.absolutePath !in unsettled }
        }

    /**
     * Where a new output is staged: "pendente-novo.ponte", or the first free
     * "pendente-novo-N.ponte" when an earlier staged copy is still there (the core
     * did not call it settled, so it may hold the only copy of some work).
     */
    fun stagedTarget(dir: File): File {
        val first = File(dir, STAGED)
        if (!first.exists()) return first
        var n = 2
        while (true) {
            val next = File(dir, STAGED.removeSuffix(".ponte") + "-" + n + ".ponte")
            if (!next.exists()) return next
            n++
        }
    }

    /**
     * The pending copies in [dir], read again by every exchange until the core calls
     * them settled: "pendente.ponte" and the outputs staged beside it. A copy the core
     * kept aside ([ARCHIVE_MARK]) and a half-written one (".parte") are not among them.
     */
    fun pendingCopies(dir: File): List<File> =
        (dir.listFiles() ?: emptyArray()).filter {
            it.isFile && it.name.startsWith("pendente") && it.name.endsWith(".ponte") &&
                !it.name.contains(ARCHIVE_MARK)
        }.sortedBy { it.name }

    /**
     * Keeps [from] as [to] so that [to] is either the old file or the whole
     * new one, never a part: written beside it, forced to disk, then renamed.
     */
    fun keep(from: File, to: File) {
        val part = File(to.parentFile, to.name + ".parte")
        try {
            from.inputStream().use { input ->
                java.io.FileOutputStream(part).use { out ->
                    input.copyTo(out, BUFFER)
                    out.flush()
                    out.fd.sync()
                }
            }
            if (!part.renameTo(to)) {
                // Some file systems do not rename over an existing file.
                to.delete()
                if (!part.renameTo(to)) throw PonteException("Não foi possível guardar as alterações neste aparelho. Libere espaço e tente de novo.")
            }
        } finally {
            part.delete()
        }
    }
}
