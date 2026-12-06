package io.github.demusis.ponte

import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

/**
 * F6d (§6.1, §6.3): "Mover para a Lixeira" um projeto no celular. O celular não tem tela de Lixeira:
 * logo depois, o Desfazer o traz de volta pela passagem que o núcleo devolveu.
 */
class LixeiraProjetoTest {
    @Test fun aRespostaDeMoverTrazAPassagemDoDesfazer() {
        assertEquals("p1", JSONObject("""{"trashed":true,"passage":"p1"}""").toTrashedPassage())
        assertEquals("", JSONObject("""{"trashed":true}""").toTrashedPassage())
        assertEquals("", JSONObject("""{"trashed":true,"passage":null}""").toTrashedPassage())
    }

    @Test fun comPassagemOAvisoOfereceDesfazer() {
        assertEquals(
            "Projeto movido para a Lixeira. Para restaurar, toque em Desfazer agora ou use a Lixeira no computador.",
            PhoneWords.PROJECT_TRASHED
        )
        val notice = ProjectRules.trashedNotice("p1")
        assertEquals(PhoneWords.PROJECT_TRASHED, notice.text)
        assertEquals("Desfazer", notice.action)
    }

    @Test fun semPassagemNaoHaDesfazer() {
        val notice = ProjectRules.trashedNotice("")
        assertNull(notice.action)
        assertEquals("Projeto movido para a Lixeira. Ele pode ser restaurado na Lixeira do Ponte no computador.", notice.text)
    }

    @Test fun oDesfazerDizQueOProjetoVoltou() {
        assertEquals("Projeto restaurado.", PhoneWords.PROJECT_RESTORED)
        assertEquals(
            "Não foi possível desfazer. Restaure o projeto na Lixeira do Ponte no computador.",
            PhoneWords.PROJECT_UNDO_FAILED
        )
    }

    @Test fun aPerguntaEOBotaoFalamEmLixeira() {
        assertEquals("Mover o projeto para a Lixeira?", PhoneWords.PROJECT_TRASH_TITLE)
        assertEquals("Mover para a Lixeira", PhoneWords.PROJECT_TRASH_ACTION)
        assertEquals(
            "“Obra A” vai para a Lixeira. Não há tarefas nele.",
            ProjectRules.deleteQuestion("Obra A", 0)
        )
        assertEquals(
            "“Obra A” vai para a Lixeira. A tarefa dele continua em Tarefas, ligada ao projeto.",
            ProjectRules.deleteQuestion("Obra A", 1)
        )
        assertEquals(
            "“Obra A” vai para a Lixeira. As 5 tarefas dele continuam em Tarefas, ligadas ao projeto.",
            ProjectRules.deleteQuestion("Obra A", 5)
        )
    }

    // ---- revisão B4: o nome de uma categoria da Lixeira não oferece "Criar"

    @Test fun aListaDeCategoriasTrazOsNomesDaLixeira() {
        assertEquals(listOf("Categoria Lixo"), JSONObject("""{"categories":[],"in_trash":["Categoria Lixo"]}""").trashedCategoryNames())
        assertEquals(emptyList<String>(), JSONObject("""{"categories":[]}""").trashedCategoryNames())
    }

    @Test fun umNomeDaLixeiraNaoOfereceCriarEDizOndeEsta() {
        val all = listOf(Category("1", "Urgente", 0, false))
        val inTrash = listOf("Categoria Lixo")
        assertEquals(false, CategoryRules.canCreate(" categoria  LIXO ", all, inTrash))
        assertEquals(true, CategoryRules.canCreate("Outra", all, inTrash))
        assertEquals("Categoria Lixo", CategoryRules.trashedName("categoria lixo", inTrash))
        assertNull(CategoryRules.trashedName("Outra", inTrash))
        assertEquals(
            "“Categoria Lixo” está na Lixeira. Para usá-la de novo, restaure-a na Lixeira do Ponte no computador.",
            CategoryRules.inTrashNotice("Categoria Lixo")
        )
        val full = (1..CategoryRules.MAX_CATEGORIES - 1).map { Category("$it", "C$it", 0, false) }
        assertEquals(false, CategoryRules.canCreate("Nova", full, inTrash))
    }

    @Test fun oLimiteComCategoriasNaLixeiraApontaParaOComputador() {
        assertEquals(
            "Já existem 100 categorias, o máximo permitido (3 delas na Lixeira). Apague alguma de vez na Lixeira do Ponte no computador antes de criar outra.",
            PhoneWords.adapt("Já existem 100 categorias, o máximo permitido (3 delas na Lixeira). Apague alguma de vez antes de criar outra.")
        )
    }

    @Test fun recusasDaLixeiraNasPalavrasDoCelular() {
        assertEquals(
            "Há um projeto com este nome na Lixeira. Restaure-o ou apague-o de vez na Lixeira do Ponte no computador.",
            PhoneWords.adapt("Há um projeto com este nome na Lixeira. Restaure-o ou apague-o de vez na Lixeira.")
        )
        assertEquals(
            "Há uma categoria com este nome na Lixeira. Restaure-a ou apague-a de vez na Lixeira do Ponte no computador.",
            PhoneWords.adapt("Há uma categoria com este nome na Lixeira. Restaure-a ou apague-a de vez na Lixeira.")
        )
        assertEquals(
            "A categoria está na Lixeira. Para usá-la de novo, restaure-a na Lixeira do Ponte no computador.",
            PhoneWords.adapt("A categoria está na Lixeira. Restaure-a em Ajustes ▸ Lixeira antes de alterá-la.")
        )
    }
}
