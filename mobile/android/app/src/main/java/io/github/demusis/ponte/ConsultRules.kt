package io.github.demusis.ponte

/** The library open only for consulting on this phone (its update could not be done): the words of the band and what each answer of the core does to it. */
internal object ConsultRules {
    const val TITLE = "Acervo aberto só para consulta"
    const val RETRY = "Tentar de novo"
    const val UPDATED = "O acervo foi atualizado e já pode ser alterado."

    /**
     * The notice in force after the core answered whether the library is only for consulting ([consulta]) and
     * with what words ([aviso]): empty once it may be written; [before] is kept when the answer brings no words.
     */
    fun after(consulta: Boolean, aviso: String, before: String): String =
        if (!consulta) "" else aviso.ifEmpty { before }
}

/** The band at the top of the main screen and of Ajustes ▸ Sincronização; [busy] disables its button. */
internal data class ConsultBand(val text: String, val busy: Boolean, val onRetry: () -> Unit)
