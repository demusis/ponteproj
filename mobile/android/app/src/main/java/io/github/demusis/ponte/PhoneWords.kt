package io.github.demusis.ponte

import java.io.FileNotFoundException
import java.io.IOException
import java.io.InterruptedIOException
import java.net.ConnectException
import java.net.NoRouteToHostException
import java.net.SocketException
import java.net.SocketTimeoutException
import java.net.UnknownHostException

/** A failure whose message is already written for the person (no further rewriting needed). */
internal open class PonteException(message: String) : Exception(message)

/**
 * Words of the screen, free of Android types so plain JUnit can test them: the texts that come
 * from the shared core are written for the computer ("deste computador", a file path in the
 * message...) and are rewritten here for the phone; failures of the system become sentences.
 */
internal object PhoneWords {
    const val NO_CONNECTION = "Sem conexão com a internet. Confira a rede e tente de novo."
    const val TIMEOUT = "A conexão demorou demais. Tente de novo."
    const val NO_SPACE = "Não há espaço livre no aparelho. Libere espaço e tente de novo."
    const val NO_MEMORY = "A memória do aparelho não foi suficiente. Feche outros aplicativos e tente de novo."
    const val FILE_NOT_FOUND =
        "O arquivo de sincronização não foi encontrado no Drive. Em Ajustes, toque em Trocar arquivo e escolha-o de novo."
    const val FILE_DENIED =
        "O Ponte de bolso perdeu o acesso ao arquivo de sincronização. Em Ajustes, toque em Trocar arquivo e escolha-o de novo."
    const val INTERNAL =
        "Falha interna do Ponte de bolso. Feche e abra o Ponte de bolso; se continuar, sincronize pelo computador e avise quem cuida do Ponte."
    const val GENERIC = "Não foi possível concluir. Tente de novo; se continuar, feche e abra o Ponte de bolso."

    // Recursos (rooms, books, equipment and their uses): the words of the computer's Recursos area.
    // A booking or loan is a "uso", never a "registro" or an "atendimento".
    const val RES_AREA = "Recursos"
    const val RES_USES = "Usos"
    const val RES_USE_TITLE = "Uso"
    const val RES_RESOURCE_TITLE = "Recurso"
    const val RES_WHO = "Quem"
    const val RES_SECTOR = "Setor"
    const val RES_PURPOSE = "Finalidade"
    const val RES_START = "Início"
    const val RES_END = "Fim previsto"
    const val RES_RETURNED = "Devolvido em"
    const val RES_STATUS = "Situação"
    const val RES_NOTES = "Observações"
    const val RES_QUANTITY = "Quantidade"
    const val RES_LOCATION = "Onde fica"
    const val RES_IDENTIFICATION = "Identificação"
    const val RES_OVERDUE = "Atrasado"
    const val RES_INACTIVE = "Fora de uso"
    const val RES_TODAY_LINE = "Reservas de hoje"
    const val RES_OVERDUE_LINE = "Devoluções atrasadas"
    const val RES_SEARCH_USES = "Buscar por recurso, quem ou finalidade"
    const val RES_SEARCH_RESOURCES = "Buscar por nome ou local"

    /** Every text above that names the thing, to check the vocabulary ("uso", never "registro"/"atendimento"). */
    val RES_TEXTS: List<String> = listOf(
        RES_AREA, RES_USES, RES_USE_TITLE, RES_RESOURCE_TITLE, RES_WHO, RES_SECTOR, RES_PURPOSE, RES_START, RES_END,
        RES_RETURNED, RES_STATUS, RES_NOTES, RES_QUANTITY, RES_LOCATION, RES_IDENTIFICATION, RES_OVERDUE,
        RES_INACTIVE, RES_TODAY_LINE, RES_OVERDUE_LINE, RES_SEARCH_USES, RES_SEARCH_RESOURCES
    )

    /** The confirmation before deleting a task: there is no Lixeira screen on the phone. */
    const val DELETE_TASK_ASK =
        "A tarefa vai para a Lixeira e sai das listas. Para trazê-la de volta mais tarde, restaure-a na Lixeira do Ponte no computador. " +
            "Logo depois de excluir, o Desfazer também a traz de volta."
    const val TASK_DELETED = "Tarefa excluída."
    const val TASK_RESTORED = "Tarefa restaurada."

    // A project goes to the Lixeira (F6d); the phone has no Lixeira screen, only the Desfazer.
    const val PROJECT_TRASHED =
        "Projeto movido para a Lixeira. Para restaurar, toque em Desfazer agora ou use a Lixeira no computador."
    const val PROJECT_TRASHED_NO_UNDO = "Projeto movido para a Lixeira. Ele pode ser restaurado na Lixeira do Ponte no computador."
    const val PROJECT_RESTORED = "Projeto restaurado."
    const val PROJECT_UNDO_FAILED = "Não foi possível desfazer. Restaure o projeto na Lixeira do Ponte no computador."
    const val PROJECT_TRASH_TITLE = "Mover o projeto para a Lixeira?"
    const val PROJECT_TRASH_ACTION = "Mover para a Lixeira"

    /**
     * The Drive file became the stub of the shared file's new format (F2b): the person picks the
     * new file, [name], once, in the existing "Trocar arquivo" of Ajustes. Nothing changed here.
     */
    fun movedFile(name: String) =
        "O arquivo de sincronização do computador foi atualizado para o formato novo do Ponte. " +
            "Em Ajustes, toque em Trocar arquivo e escolha $name, na mesma pasta do Drive. " +
            "Isso só precisa ser feito uma vez; nada foi alterado neste aparelho."

    /** "1 tarefa" or "3 tarefas". */
    fun plural(n: Int, one: String, many: String) = if (n == 1) "1 $one" else "$n $many"

    private val any = setOf(RegexOption.DOT_MATCHES_ALL)

    // A file-system path: Android style (/data/user/0/...) or Windows style (C:\...). Never
    // starts in the middle of a word, and leaves the sentence's own final punctuation alone.
    private const val SEG = """[^\s/"“”()]+"""
    private const val PATH = """(?<![\w/:.\-])(?:/(?:$SEG/)+(?:$SEG)?|[A-Za-z]:\\[^\s"“”()]*)(?<![.,;:])"""

    private val OS_ERROR = Regex("""\s*:\s*[^:]*?\(os error \d+\)""")
    private val ANY_PATH = Regex(PATH)

    /** src/intranet.rs (`archive_advice`): the guard copy could not be kept aside for lack of space. */
    private val GUARD_NO_SPACE = Regex(
        """A cópia de segurança deste computador tem (.+?) que não (está|estão) no resultado desta sincronização """ +
            """\((.*)\), e não foi possível guardá-la à parte \(.*\)\. Falta espaço no disco"""
    )

    /** The core's question of joining the folder, with the part about the work waiting here ([kept]; null: none). */
    private fun joinQuestion(kept: String?) = Regex(
        """\[confirmar-substituicao\] (A cópia da pasta mudou desde a pergunta \(.+?\)\. Confirme de novo para continuar\. )?""" +
            """Este computador ainda não sincronizou com esta pasta e tem (.+?) no acervo\. .*?pelo da pasta \(Pasta “[^”]*”, (.+?)\); """ +
            """o que só existe aqui deixa de aparecer""" + (if (kept == null) """\.""" else """, exceto [^.]*?""" + Regex.escape(kept)) + """.*""",
        any
    )

    private fun joinAnswer(work: String) = "$1Este aparelho ainda não sincronizou com este arquivo e tem $2 no acervo. " +
        "Ao entrar, o acervo daqui passa a ser o do arquivo ($3). $work Antes, uma cópia do acervo daqui é guardada neste aparelho."

    /**
     * Messages of the core (sharedfolder.rs, intranet.rs, mobile/rust/src/lib.rs), most specific
     * first. Each one is matched whole, so nothing else is touched.
     */
    private val sentences: List<Pair<Regex, String>> = listOf(
        // src/intranet.rs (F2b): the Drive file is the stub of the new format
        Regex("""O arquivo da pasta foi atualizado\. Escolha em Ajustes o arquivo ([^\s,]+), na mesma pasta do Drive\.""") to
            movedFile("$1"),
        // mobile/rust/src/lib.rs:44
        Regex("""Falha interna no núcleo do Ponte\.""") to INTERNAL,
        // mobile/rust/src/lib.rs:139
        Regex("""O arquivo de sincronização não foi encontrado\.""") to FILE_NOT_FOUND,
        // mobile/rust/src/lib.rs:124
        Regex("""Digite a frase-senha da sincronização\.""") to "Digite a senha de sincronização.",
        // src/sharedfolder.rs:203
        Regex("""Senha de sincronização incorreta, ou arquivo danificado ou ainda sendo gravado pela nuvem\. Confira a senha e espere a pasta terminar de sincronizar\.""") to
            "Senha de sincronização incorreta, ou o arquivo está danificado ou ainda sendo gravado pelo Drive. " +
            "Confira a senha e espere o Drive terminar de sincronizar.",
        // src/intranet.rs:2324
        Regex("""A cópia em .+? foi gravada por um Ponte mais novo; atualize o Ponte neste computador\.""", any) to
            "O arquivo de sincronização foi gravado por uma versão mais nova do Ponte. Atualize o Ponte de bolso.",
        // src/sharedfolder.rs:164
        Regex("""Atualize o Ponte\.""") to "Atualize o Ponte de bolso.",
        // src/intranet.rs:2319
        Regex("""A pasta .+? contém outro acervo, não o deste computador\. Retire-a da lista ou escolha outro arquivo\.""", any) to
            "O arquivo de sincronização é de outro acervo, não o deste aparelho. " +
            "Em Ajustes, toque em Trocar arquivo e escolha o arquivo certo.",
        // src/sharedfolder.rs:131 and 180
        Regex("""Não foi possível ler $PATH\.""") to "Não foi possível ler o arquivo de sincronização.",
        // src/sharedfolder.rs:137 and 143
        Regex("""$PATH não é um arquivo de sincronização do Ponte\.""") to
            "O arquivo escolhido não é um arquivo de sincronização do Ponte. " +
            "Em Ajustes, toque em Trocar arquivo e escolha o arquivo certo.",
        // src/sharedfolder.rs:265
        Regex("""A pasta $PATH não está acessível\.""") to "A pasta do arquivo de sincronização não está acessível.",
        // src/sharedfolder.rs:287
        Regex("""Não foi possível gravar $PATH\.""") to "Não foi possível gravar o arquivo de sincronização.",
        // src/intranet.rs:2297
        Regex("""Nenhuma pasta está acessível agora \(.*?\)\. Conecte o pendrive ou espere a nuvem ficar disponível\.""", any) to
            "O arquivo de sincronização não está acessível agora. Espere o Drive ficar disponível e tente de novo.",
        // src/folder_health.rs (too_big_message): the library does not fit in the file; the Lixeira and the
        // attachments are handled on the computer.
        Regex("""Nenhuma pasta pôde ser gravada: O acervo passa de 512 MB e não cabe no arquivo de sincronização( \(daria [^)]*\))?\. Nada foi gravado\. .*?As alterações continuam guardadas neste computador\.""", any) to
            "O acervo passa de 512 MB e não cabe no arquivo de sincronização$1. Nada foi gravado. ${FolderRoom.ADVICE} " +
            "As alterações continuam guardadas neste aparelho.",
        // src/intranet.rs (sync_with_folders, the first exchange on the file of the new format): the same refusal
        // by size, in the words of 0.51 (the Lixeira and the attachments are handled on the computer).
        Regex("""A atualização do arquivo da pasta parou: O acervo passa de 512 MB e não cabe no arquivo de sincronização( \(daria [^)]*\))?\. Nada foi gravado\. .*?Os arquivos antigos ficaram como estavam e as alterações continuam guardadas neste computador; a próxima sincronização continua de onde parou\.""", any) to
            "O acervo passa de 512 MB e não cabe no arquivo de sincronização$1. Nada foi gravado. ${FolderRoom.ADVICE} " +
            "As alterações continuam guardadas neste aparelho.",
        // src/intranet.rs:2794
        Regex("""Nenhuma pasta pôde ser gravada: .*?\. As alterações continuam guardadas neste computador\.""", any) to
            "Não foi possível gravar o arquivo de sincronização. As alterações continuam guardadas neste aparelho.",
        // src/intranet.rs:2382
        Regex("""A pasta ainda não recebeu a versão mais recente \(revisão \d+ na pasta, \d+ neste computador\)\. Espere a nuvem terminar de sincronizar e tente de novo\.""") to
            "O Drive ainda não entregou a versão mais recente do arquivo de sincronização. " +
            "Espere o Drive terminar de sincronizar e tente de novo.",
        // src/intranet.rs:2396
        // E1: asked on the screen ("Entrar na pasta"); what changed since the last question, if anything, goes first,
        // then what of the work waiting here goes in: now, once a computer updates the file, or nothing of it.
        joinQuestion("que ficam guardados aqui") to joinAnswer(
            "Os registros, tarefas e fotos criados aqui que esperam envio ficam guardados neste aparelho e entram no arquivo " +
                "quando um computador o atualizar (não aparecem aqui até lá); o que não puder entrar fica anotado no fim da sincronização."
        ),
        joinQuestion("que entram na pasta") to joinAnswer(
            "Os registros, tarefas e fotos criados aqui que esperam envio entram nele; o que não puder entrar fica anotado no fim da sincronização."
        ),
        joinQuestion(null) to joinAnswer("O que foi feito aqui e espera envio não entra nele; fica anotado no fim da sincronização."),
        Regex("""A cópia da pasta mudou desde a pergunta""") to "O arquivo mudou desde a pergunta",
        // Any other question of the kind: never its mark.
        Regex("""\[confirmar-substituicao\] ?""") to "",
        // src/intranet.rs:2271
        Regex("""A pasta compartilhada não está ativa neste computador\.""") to
            "A sincronização não está ativa neste aparelho. Em Ajustes, toque em Trocar arquivo e escolha-o de novo.",
        // src/intranet.rs:4334 (the person cannot decide on the phone)
        Regex("""⚠ (\d+ conflitos? de edição) para decidir""") to "$1 para resolver no computador",
        // src/intranet.rs:4340: the phone has a single file, which is on the Drive
        Regex("""gravado em 1 pasta""") to "gravado no Drive",
        // src/intranet.rs:4323
        Regex("""de outras pastas""") to "de outras cópias",
        // src/intranet.rs:4351 and 4353: the revision number means nothing to the person
        Regex("""\s*\(revisão \d+\)""") to "",
        // src/projects.rs, src/categories.rs (F6b): a name taken in the Lixeira, which is on the computer
        Regex("""(Restaure-[oa] ou apague-[oa] de vez na Lixeira)\.""") to "$1 do Ponte no computador.",
        // src/categories.rs, src/projects.rs: the limit counts the Lixeira, which is on the computer
        Regex("""(na Lixeira\)\. Apague (?:alguma|algum) de vez) (antes de criar)""") to "$1 na Lixeira do Ponte no computador $2",
        // src/trash.rs (CATEGORY_IN_TRASH): Ajustes ▸ Lixeira exists only on the computer
        Regex("""A categoria está na Lixeira\. Restaure-a em Ajustes ▸ Lixeira antes de alterá-la\.""") to
            "A categoria está na Lixeira. Para usá-la de novo, restaure-a na Lixeira do Ponte no computador."
    )

    /** Fragments of "this computer" (src/intranet.rs:2513..4312), for what is left. */
    private val words: List<Pair<String, String>> = listOf(
        "neste computador" to "neste aparelho",
        "deste computador" to "deste aparelho",
        "Este computador" to "Este aparelho",
        "este computador" to "este aparelho"
    )

    /** Opens what the exchange tells about copies kept aside (items it could not prove are in the result). */
    const val SYNC_NOTES_HEADER = "Atenção (nada foi apagado):"

    /**
     * What the exchange says about copies it kept aside and why ([notes] of the core's answer),
     * for the phone: each note on its own line, a file kept aside named by its file name (the
     * folder is the app's own), after [SYNC_NOTES_HEADER]; "" when there is nothing to tell.
     */
    fun syncNotes(notes: List<String>): String {
        val lines = notes.map { it.trim() }.filter { it.isNotEmpty() }.map { note ->
            adapt(ANY_PATH.replace(note) { m -> m.value.substringAfterLast('/').substringAfterLast('\\') })
        }
        return if (lines.isEmpty()) "" else (listOf(SYNC_NOTES_HEADER) + lines).joinToString("\n")
    }

    /**
     * A failure after the core already kept copies aside (the upload to Drive, its check):
     * the failure ([explain], told as a Drive failure) and then [notesText] ([syncNotes]), so
     * what was kept and where is never lost behind the error.
     */
    fun failureWithNotes(e: Throwable, fallback: String, notesText: String): String =
        explain(e, fallback, driveFile = true) + if (notesText.isEmpty()) "" else "\n" + notesText

    /**
     * Rewrites a text that came from the core (a status, a summary or an error, never document
     * data) for the phone; text it does not know is returned as it was.
     */
    fun adapt(text: String): String {
        GUARD_NO_SPACE.find(text)?.let { m ->
            return "A cópia de segurança deste aparelho tem ${m.groupValues[1]} que não ${m.groupValues[2]} no " +
                "resultado desta sincronização (${m.groupValues[3]}) e não pôde ser guardada à parte: falta espaço. " +
                "Libere espaço no celular; a próxima sincronização tenta de novo. Nada foi gravado nem substituído."
        }
        if (text.contains("No space left on device")) return NO_SPACE
        var t = OS_ERROR.replace(text, "")
        for ((re, to) in sentences) t = re.replace(t, to)
        for ((from, to) in words) t = t.replace(from, to)
        if (ANY_PATH.containsMatchIn(t)) {
            t = ANY_PATH.replace(t, "")
            t = t.replace(Regex("""[ \t]{2,}"""), " ").replace(Regex("""\s+([.,;:])"""), "$1").trim()
        }
        return t
    }

    /**
     * A sentence for a failure caught on the phone. A message written for the person (ours, or
     * the core's) is kept; the failures of the system are told by kind; anything else becomes
     * [fallback]. [driveFile] says the failure happened reading or writing the Drive file.
     */
    fun explain(e: Throwable, fallback: String = GENERIC, driveFile: Boolean = false): String {
        var t: Throwable? = e
        var depth = 0
        while (t != null && depth < 6) {
            when {
                t is PonteException -> return adapt(t.message ?: fallback)
                t is OutOfMemoryError -> return NO_MEMORY
                t is SocketTimeoutException -> return TIMEOUT
                t is InterruptedIOException -> return TIMEOUT
                t is UnknownHostException || t is ConnectException || t is NoRouteToHostException -> return NO_CONNECTION
                t is FileNotFoundException && driveFile -> return FILE_NOT_FOUND
                t is SecurityException && driveFile -> return FILE_DENIED
                t is IOException && (t.message ?: "").let { it.contains("ENOSPC") || it.contains("No space left") } -> return NO_SPACE
                t is SocketException -> return NO_CONNECTION
            }
            t = t.cause
            depth++
        }
        return fallback
    }
}
