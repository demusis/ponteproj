# Ponte — Assistente documental SIGADOC

O **Ponte** é um programa para Windows que guarda, no seu computador, os documentos que você importa do SIGADOC, com texto, PDFs e histórico de tramitação. Com eles guardados, você anota, prepara minutas, acompanha prazos (com um aviso diário do Windows, se você quiser), controla as demandas do gabinete, reserva salas, livros e equipamentos e, se quiser, trabalha em equipe.

Ele tem duas partes, que funcionam juntas:

- o **aplicativo**, que abre pelo menu Iniciar e guarda tudo;
- a **extensão do navegador** (Chrome ou Edge), que coloca o botão **Importar para o assistente** nas páginas do SIGADOC e, se você ligar, um painel para guardar conversas no WhatsApp Web ([5.8](#58-conversas-do-whatsapp)).

**O que o Ponte não faz:** ele nunca envia nada ao SIGADOC. Assinar, tramitar e despachar continuam sendo feitos lá. O Ponte só lê, no seu navegador, as páginas às quais você já tem acesso.

**Onde ficam os dados:** no seu computador, cifrados pela sua conta do Windows. Nada vai para a nuvem, a não ser que você escolha uma das opções de IA em nuvem ou a pasta compartilhada, que são explicadas e avisadas no próprio programa.

| | |
|---|---|
| **Instalador** | **[Baixar o Ponte para Windows](https://github.com/demusis/ponteproj/releases/latest/download/Ponte-Setup.exe)** (sempre a versão mais recente) |
| **Extensão do navegador** | [Ponte na Chrome Web Store](https://chromewebstore.google.com/detail/hhppmkbmainkdfmcfeaanknlnfgihnah) (serve para Chrome e Edge; exige o Ponte 0.19.3 ou posterior) |
| **Guia rápido** | [`GUIA_DO_USUARIO.md`](GUIA_DO_USUARIO.md), em onze seções curtas. Dentro do programa: **Ajuda**, na barra lateral |
| **Celular (Android)** | **Ponte de bolso**, que acompanha o Ponte pela pasta compartilhada: [`mobile/README.md`](mobile/README.md) |
| **Para quem mexe no código** | [`CONTRIBUINDO.md`](CONTRIBUINDO.md): módulos, build, testes e publicação |
| **Versão** | 0.54.1 (extensão 0.4.1; Ponte de bolso 0.30.0) — notas de cada versão em [Releases](https://github.com/demusis/ponteproj/releases) |
| **Requisitos** | Windows 10 ou 11, Chrome ou Edge, acesso ao SIGADOC. Não precisa de administrador |
| **Autoria** | Carlo Ralph De Musis e João Gabriel Bezerra Estrela — ver [Autoria e licença](#14-autoria-e-licença) |
| **Licença** | [MIT](LICENSE) |

---

## Sumário

1. [Instalar em 5 minutos](#1-instalar-em-5-minutos)
2. [Conceitos em uma página](#2-conceitos-em-uma-página)
3. [A janela do Ponte](#3-a-janela-do-ponte)
4. [Um passeio com um documento de exemplo](#4-um-passeio-com-um-documento-de-exemplo)
5. [Documentos](#5-documentos)
6. [Tarefas e prazos](#6-tarefas-e-prazos)
7. [Atendimentos (controle do gabinete)](#7-atendimentos-controle-do-gabinete)
8. [Mais de um computador: equipe e pasta compartilhada](#8-mais-de-um-computador-equipe-e-pasta-compartilhada)
9. [IA opcional](#9-ia-opcional)
10. [Dados, segurança, backup e lixeira](#10-dados-segurança-backup-e-lixeira)
11. [Solução de problemas](#11-solução-de-problemas)
12. [Perguntas frequentes](#12-perguntas-frequentes)
13. [Para desenvolvedores](#13-para-desenvolvedores)
14. [Autoria e licença](#14-autoria-e-licença)

---

## 1. Instalar em 5 minutos

Tudo é instalado na sua conta do Windows. Não é preciso senha de administrador.

### Passo a passo

1. **Baixe o instalador** por este link direto, que sempre aponta para a versão mais recente:
   **<https://github.com/demusis/ponteproj/releases/latest/download/Ponte-Setup.exe>**
2. **Dê dois cliques** em `Ponte-Setup.exe` e avance até o fim. Pode deixar marcado **Abrir o Ponte agora**.
   Se o Windows mostrar o aviso "O Windows protegeu o computador", clique em **Mais informações** e em **Executar assim mesmo**: o instalador não é assinado por uma autoridade paga.
3. **Feche e abra o navegador** (Chrome ou Edge).
4. **Instale a extensão**, uma única vez, por um destes dois caminhos:
   - **Pela loja (recomendado):** na tela inicial do Ponte, no card **Primeiros passos**, passo **Extensão instalada no Chrome ou no Edge**, clique em **Abrir a loja de extensões**; ou abra <https://chromewebstore.google.com/detail/hhppmkbmainkdfmcfeaanknlnfgihnah>. Clique em **Adicionar ao Chrome**. No Edge, permita antes "extensões de outras lojas".
   - **Pela pasta instalada (alternativa, sem acesso à loja):** no mesmo passo, abra **Instalar pela pasta (alternativa)** e clique em **Copiar caminho** (**Abrir pasta** mostra a pasta no Explorador de Arquivos). No navegador, abra `chrome://extensions` (ou `edge://extensions`), ative o **Modo do desenvolvedor**, clique em **Carregar sem compactação** e cole o caminho na barra de endereço da janela que abre.
5. **Feche e abra o navegador** de novo.

### Como saber se deu certo

| Onde olhar | O que deve aparecer |
|---|---|
| Tela inicial do Ponte, card **Primeiros passos** | **Ponte ligado ao navegador** marcado, com *Registrado para o Chrome e Edge.* |
| Ícone da extensão, na barra do navegador | *✓ Ligado ao Ponte 0.54.1.* (a versão instalada) |
| Uma ficha de documento no SIGADOC | o painel **Importar para o assistente**, no canto inferior direito |

O passo **Extensão instalada no Chrome ou no Edge** só é marcado depois que o primeiro documento chega pela extensão; **Primeiro documento importado**, quando o acervo já tem documentos do SIGADOC. Se algum dos três itens da tabela não aparecer, vá para [Solução de problemas](#11-solução-de-problemas).

### O que o instalador faz

- Copia o programa para `%LOCALAPPDATA%\Programs\PonteProj\vX.Y.Z` e a extensão para `%LOCALAPPDATA%\Programs\PonteProj\extension`.
- Registra a ligação entre o navegador e o Ponte, para o Chrome e para o Edge, só na sua conta do Windows.
- Cria o atalho **Ponte** no menu Iniciar (e na área de trabalho, se você marcar).
- **Faz uma cópia de segurança do acervo** antes de mudar qualquer coisa: uma cópia consistente e conferida, feita pelo próprio programa novo, da pasta de dados que o Ponte usa (inclusive a definida em `PONTEPROJ_DATA_DIR`), em `backups\antes-de-instalar-vX.Y.Z-AAAAMMDD-HHMMSS.sqlite3`, mesmo com o Ponte aberto. Se a cópia falhar, o instalador avisa e deixa você **cancelar a instalação** (o padrão) ou continuar sem cópia; na instalação silenciosa, ele cancela sozinho (código de saída 7).
- Remove as versões antigas do programa.

### Atualizar e desinstalar

- **Atualizar:** feche o Ponte e rode o instalador novo. Seus dados são mantidos. A extensão da loja se atualiza sozinha. Para saber se há versão nova, use **Ajustes ▸ Sobre o Ponte ▸ Verificar se há versão nova** ([10.6](#106-o-que-sai-do-computador)); o Ponte não baixa nem instala nada sozinho. Em equipe ou com o celular, atualize o computador principal primeiro ([6.11](#611-atualizar-entre-versões-formato-do-acervo)).
- **Desinstalar:** em *Configurações ▸ Aplicativos instalados* do Windows. Os seus dados **não** são apagados; eles ficam em `%LOCALAPPDATA%\PonteProj`.
- **Outra pessoa no mesmo computador:** cada conta do Windows instala o Ponte para si e tem o próprio acervo. Uma conta não vê os dados da outra.

---

## 2. Conceitos em uma página

Vale ler antes de usar: são as palavras que aparecem nas telas.

| Palavra | O que é |
|---|---|
| **Acervo** | O arquivo do Ponte no seu computador, com tudo o que você importou e escreveu. É cifrado pela sua conta do Windows. |
| **Documento** | Um processo, ofício, memorando ou outro expediente do SIGADOC que você importou. No SIGADOC, processo e expediente são igualmente "documentos", e é assim que o Ponte os trata. Cada um tem um número oficial, como `ORG-OFI-2026/00042`. |
| **Versão importada** | Uma fotografia do documento no momento da importação. Importar de novo depois de um despacho cria uma nova versão; as anteriores ficam guardadas. |
| **Registro manual** | Um documento que você mesmo cria, para o que não está no SIGADOC: uma ligação, um e-mail, um ofício em papel, uma conversa do WhatsApp. Recebe um número próprio, como `MANUAL-2026/0007`. |
| **Ficha** | A tela de um documento, com quatro abas: Resumo, Documento, Notas e minutas, Mais. |
| **Tarefa** | Uma providência a tomar sobre um documento, com responsável e prazo. Em geral pertence a um documento, mas pode existir sem documento ([6.1](#61-a-área-tarefas)). |
| **Atendimento** | Uma **passagem** de um documento ou de uma demanda pelo gabinete: quando entrou, com quem está, em que situação, quando saiu. É o que muitos gabinetes controlam em planilha. O mesmo documento pode ter várias passagens, e um atendimento pode existir sem documento. |
| **Recurso** | Uma sala, um livro, um equipamento ou outra coisa que o gabinete reserva ou empresta, com uma quantidade (por exemplo, `Sala de reuniões do 2º andar`, ou `Projetor`). |
| **Uso** | Uma reserva ou um empréstimo de um recurso, com data e hora de início e de fim previsto, quem usa e, no fim, a devolução. Fica na área **Recursos**. |
| **Anexo** | Um arquivo do seu computador que você junta a um documento, a uma tarefa ou a um atendimento. Não confundir com os PDFs do SIGADOC, que vêm na importação. |
| **Minuta** | O rascunho de uma resposta, encaminhamento ou pedido de complementação, escrito no Ponte e depois colado no SIGADOC. |
| **Lixeira** | Para onde vai o que você exclui. De lá se restaura. |

**Documento, tarefa e atendimento: qual a diferença?** O documento é o conteúdo. A tarefa é o que você precisa fazer com ele. O atendimento é o registro administrativo de que ele passou pelo gabinete. Ao importar um documento do SIGADOC, o Ponte cria os três: o documento, uma tarefa de triagem e um atendimento "Em análise".

---

## 3. A janela do Ponte

```
┌──────────────┬───────────────────────────┬──────────────────────────────────────┐
│ Hoje     3   │ Documentos      [Novo ▾]  │ ← Voltar a Hoje                      │
│ Documentos   │ [Buscar...]               │ ORG-OFI-2026/00042  ● 1 em aberto   │
│ Tarefas  2   │ Todos Com tarefa Atrasados│ Abrir no SIGADOC          ⋯          │
│ Atendimentos │ Filtros                   │ Resumo Documento Notas e minutas Mais│
│ Modelos      │ ORG-OFI-2026/00042       │                                      │
│              │ Pedido de revisão...      │ Análise      Dados do documento      │
│              │ ● 1 em aberto             │ Tarefas      Atendimento      Nota   │
│              │ MANUAL-2026/0001          │                                      │
│              │ ✓ 1 concluída  Manual     │                                      │
│              │                           │                                      │
│ Ajustes      │                           │                                      │
│ Ajuda        │                           │                                      │
├──────────────┴───────────────────────────┴──────────────────────────────────────┤
│ ● em dia há 3 min     Sincronizar                                               │
└─────────────────────────────────────────────────────────────────────────────────┘
```

- **Barra lateral (esquerda):** no alto, **Buscar** (Ctrl+K) procura em todo o acervo (veja **Buscar em todo o acervo**, abaixo). Em seguida, escolhe a área. **Hoje** (Ctrl+1) é a tela em que o Ponte abre; com o acervo vazio, abre em Documentos, na tela inicial com o card **Primeiros passos** ([seção 1](#1-instalar-em-5-minutos)). **Documentos** (Ctrl+2) tem a lista de documentos e a ficha do selecionado. **Tarefas** (Ctrl+3) é a lista de tarefas. **Projetos** (Ctrl+7) reúne tarefas por objetivo, com progresso, riscos e linha do tempo ([6.10](#610-projetos)). **Atendimentos** (Ctrl+4) é o controle do gabinete. **Modelos** (Ctrl+5) é a área dos modelos de trabalho ([seção 9.5](#95-modelos-de-trabalho)). **Recursos** (Ctrl+6) é o controle de salas, livros e equipamentos (veja **A área Recursos**, abaixo). Um número vermelho em **Hoje** (tarefas atrasadas ou para hoje, mais atendimentos com prazo vencido ou para hoje), em **Tarefas** (só as tarefas atrasadas ou para hoje) e em **Recursos** (devoluções atrasadas) mostra o que pede atenção. Embaixo ficam **Ajustes** e **Ajuda**, que abre o guia curto.
- **Hoje:** a tela do começo do dia (veja abaixo, em **A área Hoje**).
- **Documentos:** a lista fica à esquerda e a ficha do documento selecionado, à direita. A lista de documentos existe só nesta área.
- **Tarefas e Atendimentos abrem com tudo.** Não seguem o documento selecionado em Documentos. Para ver só os de um documento, veja [6.1](#61-a-área-tarefas) e [7.2](#72-ver-só-os-de-um-documento).
- **Voltar:** quando você vai de uma tarefa, de um atendimento ou de Hoje até um documento, a ficha mostra no alto **Voltar à tarefa**, **Voltar ao atendimento** ou **Voltar a Hoje**, que leva de volta ao ponto de onde você veio.
- **Atalhos de teclado:**

| Atalho | O que faz |
|---|---|
| **Ctrl+1** a **Ctrl+7** | Ir para Hoje, Documentos, Tarefas, Atendimentos, Modelos, Recursos e Projetos |
| **Ctrl+K** | Abrir a busca em todo o acervo (documentos, tarefas, projetos, atendimentos e recursos), de qualquer área. Com a caixa vazia, ou começando com `>`, lista **Ações** (**Nova tarefa**, **Planejar a semana**, **Abrir ajustes e sincronização**…); `> revisar parecer 15/12` cria uma tarefa numa linha |
| **Ctrl+F** | Ir para a busca da área (Documentos, Tarefas, Atendimentos, Modelos, Recursos, Projetos); a partir de Hoje ou de Ajustes, para a busca de documentos |
| **Ctrl+N** | Criar: registro manual (em Hoje e Documentos), nova tarefa (em Tarefas: sem documento, ou do documento pelo qual a lista está filtrada), nova entrada (em Atendimentos), nova reserva (em Recursos; na aba **Recursos**, novo recurso), novo projeto (em Projetos) |
| **Ctrl+S** | Salvar o que está em edição: tarefa, atendimento, reserva ou recurso, notas do documento, modelo ou configuração de IA. Em Notas e minutas, salva a nota ou, estando a nota já salva, uma nova versão da minuta |
| **Ctrl+A** | Em Tarefas, no modo de seleção (**Selecionar**, [6.5](#65-ações-em-lote)): selecionar todas as tarefas da lista |
| **Esc** | Fechar a janela ou o painel lateral aberto, se não houver nada sem salvar. Em Tarefas, no modo de seleção: fechar a pergunta aberta e, depois, sair da seleção |

Na área **Modelos**, **Ctrl+F** (buscar modelo), **Ctrl+N** (**Novo modelo**), **Ctrl+S** (**Salvar rascunho**) e **Esc** também funcionam.

- **Barra inferior:** um ponto colorido diz como está a rede (por exemplo `● só neste computador` ou `● em dia há 3 min`). Passe o mouse para a frase completa; clicar nela abre Ajustes ▸ Equipe e sincronização. No modo pasta compartilhada, o botão **Sincronizar** ao lado sincroniza com a pasta na hora. A lista de documentos se atualiza sozinha.
- **Avisos:** mensagens como *Nota salva* e os erros aparecem numa caixa no canto inferior direito. Os de sucesso somem sozinhos; os de erro ficam até você fechar. O progresso das operações demoradas, como a IA e a sincronização, aparece na barra inferior.
- **Tema e tamanho do texto:** em Ajustes ▸ Aparência. O tema é claro ou escuro; o **Tamanho do texto** (*Normal*, *Grande* ou *Maior*) aumenta letras, ícones e botões de todo o Ponte. O menor tamanho a que a janela pode ser reduzida acompanha o tamanho do texto, sem nunca passar do tamanho da tela.
- **Ajustes** reúne o que não é trabalho do dia a dia, em onze seções:

| Seção | Para quê |
|---|---|
| **Equipe e sincronização** | Trabalhar em equipe ou em mais de um computador; conflitos de edição e alterações a enviar; no modo pasta compartilhada, o tamanho do arquivo, as cópias criadas pela nuvem e o que não sincroniza ([seção 8](#8-mais-de-um-computador-equipe-e-pasta-compartilhada), [8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)) |
| **E-mail** | Contas, pasta e filtro, lista de mensagens e importação, tudo na própria página, e o botão **Importar um e-mail salvo em arquivo (.eml)…** ([5.5](#55-registros-manuais)) |
| **Importação do SIGADOC** | Criar atendimento ao importar do SIGADOC ([7.1](#71-de-onde-vêm-os-atendimentos)) |
| **Lembretes** | Resumo diário de prazos e avisos das tarefas, no Windows: ligar ou desligar, **Horário do resumo diário** e **Mostrar um aviso de teste** ([6.6](#66-lembretes-de-prazos)) |
| **Feriados** | O **Estado**, para contar também os feriados estaduais, e **Outros dias sem expediente** (feriado da cidade, recesso, ponto facultativo; **Todo ano** vale o dia e o mês de todos os anos). Vale para todos os aparelhos que sincronizam o acervo ([6.8](#68-planejar-o-trabalho)) |
| **Inteligência artificial** | Escolher onde a IA roda ([seção 9](#9-ia-opcional)). Salva com **Salvar** ou ao sair da seção |
| **Cópia de segurança e exportação** | **Fazer cópia agora**, a cópia automática por dia, onde as cópias ficam (**Abrir pasta**), **Restaurar cópia…**, **Exportar cópia portátil…** e **Importar cópia portátil…**, **Acervos deste computador**, **Exportar dados para CSV…** ([10.3](#103-backup), [10.5](#105-exportar-dados-csv)), **Exportar tudo em pasta aberta…** ([10.5](#105-exportar-dados-csv)) e o card **Calendário (.ics)** ([6.9](#69-calendário-ics)) |
| **Categorias** | criar, renomear, colorir, arquivar e apagar as categorias de tarefas e documentos ([6.7](#67-categorias)) |
| **Lixeira** | Restaurar itens excluídos e definir o prazo de limpeza |
| **Aparência** | Tema: *Como o Windows*, *Claro* ou *Escuro*; **Tamanho do texto**: *Normal*, *Grande* ou *Maior* |
| **Sobre o Ponte** | Versão, **Guia do usuário**, **Verificar se há versão nova** ([10.6](#106-o-que-sai-do-computador)), **Autores e licença…** e endereço do projeto |

**A área Hoje.** Reúne, numa tela só, o que pede atenção no dia, sem precisar abrir cada área. Faixas no alto contam as tarefas atrasadas, as tarefas para hoje e os atendimentos com prazo vencido ou para hoje. Abaixo ficam:

- **Atrasadas** e **Para hoje:** as tarefas. O círculo à esquerda conclui a tarefa; o clique na tarefa a abre em Tarefas; o clique no documento abre a ficha dele, com **Voltar a Hoje** no alto.
- **Próximos dias:** as tarefas que vencem nos dias seguintes.
- **Atendimentos com prazo vencido ou para hoje:** um clique abre o atendimento em Atendimentos.
- **Documentos recentes:** os últimos documentos trabalhados; um clique abre a ficha.

Com recursos cadastrados, a tela mostra também um card fixo, **Recursos em uso e reservados para hoje**, numa lista só: primeiro as devoluções atrasadas, depois os recursos em uso e, por fim, as reservas de hoje; um clique abre o uso. Sem nada em uso nem reservado, o card continua na tela, com *Nenhum recurso em uso nem reservado para hoje* e o botão **Abrir Recursos**. Só some num acervo sem recursos cadastrados.

Quando nada está atrasado nem para hoje, a tela diz *Nenhuma tarefa atrasada ou para hoje*. Ao concluir uma tarefa por aqui, o aviso do canto inferior direito traz **Desfazer**, por alguns segundos.

**No celular**, o Ponte de bolso tem o **widget Hoje** para a tela inicial, com os números de tarefas atrasadas, para hoje, cobranças e entregas em risco e até quatro tarefas; com o bloqueio do aplicativo ligado, mostra só os números ([`mobile/README.md`](mobile/README.md)).

**Calendário de prazos.** No alto de Hoje, os botões **Lista** e **Calendário** trocam a visão. O calendário mostra o mês com as tarefas e os atendimentos que têm prazo: vermelho é atraso, âmbar é para hoje, azul está no prazo, e os atendimentos levam um ícone. As setas trocam de mês e **Hoje** volta ao mês atual. Clique num item para abri-lo; clique em "+N", ou num dia com itens, para listar os desse dia sob o calendário (**Fechar** esconde a lista). Tarefas concluídas e atendimentos encerrados não aparecem. Também mostra o **trabalho planejado**: cada dia do período de uma tarefa aberta traz uma linha só contornada, *▭ título*, depois dos prazos. Na lista do dia, o planejado aparece com o horário e *(planejado)*, e com *↳ depende de: …* ou *⚠ começa antes de terminar …* quando for o caso. Uma legenda sob o mês resume: faixa cheia é prazo, contorno é trabalho planejado, *⇢* é previsto (calculado pelas dependências e pela estimativa), e as ligações entre tarefas se veem na **Semana**.

**Semana.** O terceiro botão, **Semana**, mostra os sete dias (de segunda a domingo) com os blocos de trabalho das tarefas e as reservas de recursos, e os **Prazos de entrega** à parte, em cada dia. Sob o cabeçalho, a **Carga da semana** (por exemplo, *26 h planejadas de 45 h de expediente*, com uma barra) compara os períodos planejados com o expediente de 9h às 18h dos dias úteis, e cada dia mostra suas horas; um dia com mais horas que o expediente fica em âmbar, com ⚠. Tarefas sem período planejado não entram, e uma tarefa com subtarefas planejadas conta pelas subtarefas. No fim, **Ainda não planejadas** lista as tarefas abertas sem horário de trabalho. Veja [6.8](#68-planejar-o-trabalho). Quando uma tarefa tem aviso agendado, o card **Avisos agendados** aparece no alto de Hoje ([6.6](#66-lembretes-de-prazos)).

**Buscar em todo o acervo.** **Buscar**, no alto da barra lateral, ou **Ctrl+K**, abre uma caixa de busca sobre qualquer área. Digite pelo menos duas letras: o Ponte procura em documentos (número, assunto, texto, notas e PDFs), tarefas e atendimentos, e agrupa os resultados em **Documentos**, **Tarefas** e **Atendimentos**, com até 8 de cada e uma linha "e mais N" quando há outros. Nas tarefas e nos atendimentos, a busca ignora maiúsculas e acentos. As setas movem o destaque, **Enter** (ou o clique) abre o item, levando à ficha, à tarefa ou ao atendimento, e **Esc** fecha. Os projetos (pelo nome e pelo objetivo), os recursos e as reservas de recursos também são encontrados, em grupos próprios. A busca da própria área (**Ctrl+F**) continua como antes.

**Ações no Ctrl+K.** Com a caixa vazia, ou com um `>` no começo, o Ponte lista **Ações**, e não resultados: **Nova tarefa**, **Novo registro manual**, **Nova entrada em Atendimentos**, **Nova reserva**, **Abrir Hoje e pendências**, **Planejar a semana**, **Abrir documentos**, **Abrir tarefas**, **Abrir projetos**, **Abrir atendimentos**, **Abrir reservas e recursos**, **Abrir modelos**, **Abrir ajustes e sincronização** e **Abrir a ajuda (guia do usuário)**, além de **Novo projeto**; as que têm atalho mostram-no ao lado (Ctrl+1 a Ctrl+7). Depois do `>`, escreva parte do nome para filtrar (`> semana`; maiúsculas e acentos não importam). As setas e o **Enter** funcionam como nos resultados. Cada ação passa pelas proteções de sempre: com algo sem salvar, o Ponte pergunta antes de sair da tela.

**Criar uma tarefa numa linha.** Com `>` e o texto (`> revisar parecer 15/12`), a primeira linha vira *Nova tarefa: "revisar parecer" · prazo 15/12/2026*; **Enter** abre o formulário de tarefa preenchido com o título e o prazo, sem salvar nada até **Salvar**. O prazo vem no fim da linha: `hoje`, `amanhã`, um dia da semana (o próximo depois de hoje) ou `dd/mm`, `dd/mm/aaaa`; uma hora depois dele (`14:00`, `14h`) permanece no título. A tarefa fica sem documento, como em **Nova tarefa**.

**A área Recursos.** Controla o que o gabinete reserva ou empresta: salas, livros, equipamentos. Cada **recurso** é cadastrado uma vez (nome, **quantidade**, onde fica, identificação); cada reserva ou empréstimo é um **uso**, com data e hora de início e de fim previsto, quem usa, setor e finalidade. A área tem três abas: **Agora e próximos** (atrasados, em uso, hoje e os próximos dias, com busca e filtros), **Calendário** (o mês, por recurso ou todos) e **Recursos** (o cadastro). O Ponte não guarda duas reservas que passem da quantidade do recurso no mesmo horário: recusa e diz quem está com ele e até quando. Os botões **Reservar**, **Registrar uso agora**, **Registrar devolução**, **Prorrogar**, **Cancelar a reserva**, **Reabrir** e **Mover para a Lixeira…** ficam na ficha do uso; o uso pode ser ligado a um documento, a um atendimento e a uma tarefa, e **Criar tarefa de devolução** cria a tarefa com prazo no dia do fim previsto. Um recurso que já teve usos não é apagado: fica **Fora de uso**. Documentos, atendimentos e tarefas mostram os usos ligados a eles e têm **Reservar recurso…**; Hoje e o lembrete diário contam as reservas de hoje e as devoluções atrasadas. **Exportar dados para CSV…** ganha `recursos.csv` e `usos-de-recursos.csv` ([10.5](#105-exportar-dados-csv)), e **Exportar esta lista…** grava só os usos filtrados. Em equipe, duas reservas do mesmo horário feitas sem conexão viram um **conflito de edição** ([seção 8](#8-mais-de-um-computador-equipe-e-pasta-compartilhada)); os horários são os do relógio de cada computador. Uma reserva pode ser repetida (diária, semanal, mensal ou anual) em **Hoje ▸ Semana ▸ Repetir tarefa ou reserva…** ([6.8](#68-planejar-o-trabalho)); cada data é conferida de novo e, se uma estiver ocupada, nenhuma é criada. No Ponte de bolso, Recursos é só de consulta.

**Datas:** todo campo de data aceita digitar `dd/mm/aaaa` ou escolher no calendário, pelo ícone de calendário. O calendário abre o mês, com os dias da semana (D S T Q Q S S), setas ◀ ▶ para trocar de mês, hoje em destaque e os atalhos **Hoje** e **Limpar**. Uma data inválida, como `31/02/2026`, fica marcada em vermelho.

**Nada se perde ao trocar de tela.** Se há algo não salvo, o Ponte pergunta antes de sair, e ao fechar o programa lista cada pendência com um botão **Ir para**.

---

## 4. Um passeio com um documento de exemplo

Suponha que chegou ao gabinete o ofício fictício **ORG-OFI-2026/00042 — Pedido de revisão de materiais de treinamento**, com prazo de resposta em 10 dias.

### 4.1 Importar

No SIGADOC, abra o documento (a ficha dele, não a lista de resultados). No canto inferior direito da página aparece o painel da extensão, já com o documento identificado:

```
┌──────────────────────────────────────────────┐
│          Importar para o assistente          │
│ ORG-OFI-2026/00042 — Pedido de revisão de   │
│ materiais de treinamento                     │
│ Importa o texto, os PDFs e o histórico deste │
│ documento para o Ponte.                      │
│ ▸ O que será importado                       │
└──────────────────────────────────────────────┘
```

Clique no botão. Em alguns segundos aparece *Importado. O Ponte abriu o documento.*, e a janela do Ponte abre na ficha. Se algum PDF não puder ser baixado (sessão expirada, arquivo grande demais), a própria mensagem diz qual.

Nesse momento o Ponte criou três coisas: o **documento**, uma **tarefa de triagem** e um **atendimento** "Em análise" com a data de hoje e você como responsável.

### 4.2 Ler

A ficha abre na aba **Resumo**, em cartões: **Análise** (por IA, opcional), **Dados do documento**, **Tarefas**, **Atendimento** e **Nota**. A aba **Documento** traz o texto importado, os PDFs (com leitor próprio e reconhecimento de texto local), os dados do SIGADOC e o histórico de tramitação.

### 4.3 Anotar

Em **Notas e minutas**, escreva nas notas, por exemplo:

> Falar com a Coordenação de Capacitação antes de responder. Planilha anexa tem valores desatualizados (ver p. 3 do PDF).

Clique em **Salvar notas**. O ponto laranja na aba some quando tudo está salvo.

### 4.4 Criar a tarefa com prazo

No Resumo, no cartão **Tarefas**, clique em **Nova tarefa**. Preencha:

| Campo | Valor |
|---|---|
| Título | `Responder ao ofício` |
| Responsável | clique em **Eu** |
| Ação | *Responder* |
| Prazo | `13/11/2026` (digite ou use o calendário) |

Salve. A etiqueta azul embaixo do cartão do documento, na lista da esquerda, passa a mostrar `● 2 em aberto (no prazo) • Prazo: 13/11/2026`. No dia do prazo ela fica âmbar, `⏰ 1 vence hoje (+1 no prazo)`, e depois dele fica vermelha, `⚠ 1 tarefa atrasada (+1 no prazo) • Prazo: 13/11/2026`.

### 4.5 Responder

Ainda em **Notas e minutas**, na parte **Minuta**, que tem três passos:

1. **1. Partir de:** escolha o **Tipo**: *Resposta*. Para usar um modelo de trabalho, escolha-o em **Modelo de trabalho** ([seção 9.5](#95-modelos-de-trabalho)). Clique em **Começar por um modelo** (texto-base, sem IA).
2. **2. Pedir à IA (opcional):** se quiser, escreva o **Pedido desta minuta** e clique em **Gerar com IA**.
3. **3. Texto:** edite o texto e clique em **Salvar nova versão** (ou Ctrl+S, com a nota já salva).
4. **Exportar (RTF)** abre a pasta com o arquivo para o Word, ou **Copiar** para colar direto.

O texto final você cola no SIGADOC. O Ponte não tramita nem assina.

### 4.6 Concluir

Com a resposta enviada pelo SIGADOC, clique no círculo à esquerda de cada tarefa, na área **Tarefas**. O cartão passa a `✓ 2 tarefas concluídas`. Na área **Atendimentos**, abra o atendimento e clique em **Encerrar**, informando a data de saída e para onde foi.

---

## 5. Documentos

### 5.1 A lista de documentos

A lista fica na área **Documentos**, à esquerda da ficha.

- A busca procura em número, assunto, texto, notas, minutas e nos PDFs já lidos.
- Os atalhos *Todos*, *Com tarefa* e *Atrasados · N* filtram a lista na hora.
- **Filtros** abre os demais filtros e a ordem:

| Filtro | Opções |
|---|---|
| Situação das tarefas | *Todos*, *Com tarefa*, *No prazo*, *Atrasados*, *Concluídos* |
| Prioridade | todas, urgente, alta, normal, baixa, não classificada |
| Origem | *Todos*, *SIGADOC*, *Manuais* (aparece quando há registros manuais) |
| Categorias | as que você marcar, mais *Sem categoria* (aparece quando já existe alguma categoria; veja [6.7](#67-categorias)) |
| **Ordem** | *Mais recentes primeiro* (padrão), *Prazo mais próximo primeiro*, *Prioridade (urgente primeiro)*, *Número do documento*, *Assunto (A–Z)* |

- **Novo** abre um menu: **Registro manual…** cria um documento que não está no SIGADOC ([5.5](#55-registros-manuais)); na janela dele, **Colar conversa do WhatsApp** cria o registro de uma conversa ([5.8](#58-conversas-do-whatsapp)); **Importar e-mail de um arquivo (.eml)…** e **Importar da conta de e-mail…** trazem e-mails.

### 5.2 Como ler um cartão

Cada cartão mostra o número e o assunto e, embaixo, uma **etiqueta colorida** com a situação das tarefas do documento. O Ponte escolhe a etiqueta pela primeira regra que se aplicar, nesta ordem:

| Ordem | Cor da etiqueta | Quando | Exemplo |
|---|---|---|---|
| 1 | vermelha | há pelo menos uma tarefa atrasada (prazo anterior a hoje, não concluída) | `⚠ 1 tarefa atrasada (+3 no prazo) • Prazo: 20/10/2026` |
| 2 | âmbar | nenhuma atrasada, mas alguma vence hoje | `⏰ 1 vence hoje (+2 no prazo)` |
| 3 | azul | há tarefas em aberto, todas no prazo | `● 2 em aberto (no prazo) • Prazo: 13/11/2026` |
| 4 | verde | nenhuma em aberto e pelo menos uma concluída | `✓ 1 tarefa concluída` |
| 5 | cinza | o documento não tem tarefas | `○ Sem tarefas` |

Como ler os números: o primeiro conta as tarefas na situação que dá a cor (atrasadas, ou que vencem hoje), e o que vem entre parênteses são as demais tarefas em aberto. **Prazo** é o prazo mais próximo entre as tarefas em aberto. Nas etiquetas azul e âmbar, um `• ✓ 2` ao final diz quantas já foram concluídas.

O pior caso manda: um documento com uma tarefa atrasada e três no prazo recebe a etiqueta vermelha. Uma tarefa sem prazo conta como "no prazo". Só a etiqueta muda de cor; o cartão em si não.

Outras marcas do cartão: **Manual** (registro manual), `📎 N juntado(s)` (o documento tem outros juntados a ele), `↳ Juntado a …` (está juntado a outro) e *análise desatualizada* (a análise por IA foi feita sobre uma versão anterior).

**Documentos juntados.** Quando a ficha do SIGADOC diz *Juntado ao documento: …*, o Ponte liga os dois sozinho, em qualquer ordem de importação. O juntado aparece logo abaixo do principal, recuado, com a marca ↳.

### 5.3 As quatro abas da ficha

| Aba | O que tem |
|---|---|
| **Resumo** | Cartões **Análise** (botão **Analisar**, depois **Analisar de novo**; quando a análise é anterior às últimas alterações do documento, do contexto ou das notas, uma faixa avisa e também oferece **Analisar de novo**; as **Propostas (revise antes de usar)** de tarefa, atendimento e reserva abrem formulários já preenchidos, [seção 9.4](#94-propostas-conferidas-fila-e-envio); numa análise antiga, as providências sugeridas têm **Criar tarefa**), **Dados do documento** (**Ler o PDF**, **Completar contexto**), **Tarefas** (**Nova tarefa**, **Ver todas**), **Atendimento** e **Nota**; documentos parecidos. |
| **Documento** | **Arquivos (PDF)** com **Ler no Ponte** e exportação (primeiro, quando o documento tem arquivos); **Texto importado**; **Anexos** (arquivos seus); dados do SIGADOC; histórico de tramitação. |
| **Notas e minutas** | **Notas** e **Minuta**. Com a janela larga, as notas ficam à esquerda e a minuta à direita; com a janela estreita, a nota mostra as primeiras linhas, com **Editar nota** (e **Recolher**). O **Editar nota** do card Nota, no Resumo, abre esta aba com a nota aberta e o cursor nela, pronta para digitar. A minuta tem três passos. **1. Partir de:** **Tipo**, **Modelo de trabalho** e **Começar por um modelo**. **2. Pedir à IA (opcional):** **Pedido desta minuta** e os botões **Gerar com IA**, **Completar** e **Revisar**. **3. Texto:** o editor, **Salvar nova versão**, **Copiar**, **Exportar (RTF)**, **Comparar com versão ▾** e **Guardar como modelo**. Abaixo ficam as versões salvas, cada uma com **Material utilizado** quando foi gerada com IA. |
| **Mais** | Vínculos entre documentos (automáticos ou feitos por você); versões importadas, com comparação; o que foi importado e os links encontrados na página; dados técnicos, com as datas escritas como dd/mm/aaaa hh:mm. |

O alto da ficha mostra o número, as etiquetas de situação, a situação de juntada (com **Abrir documento principal**), **Abrir no SIGADOC** e o botão **⋯** (**Mais ações**), à direita, que traz **Imprimir ou salvar a ficha…** ([5.7](#57-imprimir-ou-salvar-a-ficha)) e **Excluir…** (o documento vai para a Lixeira).

### 5.4 Importar de novo o mesmo documento

Importar de novo nunca duplica. O Ponte compara o conteúdo da página (texto, PDFs e dados) com o que já está no acervo:

| A página do SIGADOC está… | O que acontece |
|---|---|
| **igual** à versão em uso | **Nada é gravado.** O painel da extensão avisa, em laranja: *"Importação ignorada: o SIGADOC mostra o mesmo conteúdo já importado em 04/11/2026 12:38. Nada foi gravado. Se o documento mudou, atualize a página (F5) e importe de novo."* O Ponte nem abre. |
| **diferente** (despacho novo, anexo novo, texto alterado) | Guarda uma **nova versão**. As anteriores ficam em **Mais ▸ Versões importadas**, com a comparação do que mudou. Análises e minutas antigas são marcadas como feitas sobre uma importação anterior. |
| igual a uma **versão anterior** (voltou atrás) | Nada novo é gravado; aquela versão volta a ser a atual, e o painel avisa. |

O painel avisa antes do clique: **Já está no Ponte — importado em…** (com **Abrir no Ponte** e o botão **Importar de novo**) ou **Ainda não está no Ponte**. Se o Ponte não responde, o aviso aparece ali mesmo, com **Tentar de novo**. O atalho **Alt+Shift+I** faz o mesmo que o botão (pode ser trocado em chrome://extensions/shortcuts). Com o Ponte já aberto, a importação traz a janela existente para a frente, no documento; não abre outra.

Se a confirmação de uma importação se perder no caminho, o botão vira **Repetir importação**. Repetir não duplica: o Ponte responde *Importação confirmada*.

**Nota e prioridade na hora de importar.** No painel, **Adicionar nota ou prioridade** abre dois campos (o link passa a dizer **Ocultar nota e prioridade**): **Nota para o Ponte**, com até 2000 caracteres, e **Prioridade** (*Não mudar*, *Baixa*, *Normal*, *Alta*, *Urgente*). Ao clicar em **Importar para o assistente**, o Ponte importa o documento e, em seguida:

- **acrescenta a nota** ao fim da nota do documento, num parágrafo novo com a data (`10/11/2026 — responder até sexta`); o que já estava escrito nunca é substituído, e repetir a mesma importação não acrescenta a mesma linha duas vezes;
- **muda a prioridade** do documento, se você escolheu uma.

O painel confirma com *Nota e prioridade enviadas.* (ou *Nota enviada.* / *Prioridade enviada.*), e os campos voltam vazios. Exige o **Ponte 0.31** e a **extensão 0.3.0**: com um Ponte mais antigo, o link não aparece e o ícone da extensão avisa que é preciso atualizar o Ponte; se o Ponte for antigo demais para receber a nota, a importação é feita sem ela e o painel diz *O Ponte instalado não recebe nota nem prioridade; a importação foi feita sem elas. Atualize o Ponte.* Se a nota ou a prioridade for recusada (mais de 2000 caracteres, por exemplo), nada é importado e o painel diz o motivo. Se for a gravação que falhar, a importação vale e o painel diz o que faltou, por exemplo *A importação foi feita, mas a nota não foi salva. Escreva a nota na ficha do documento.* (ou, quando o documento foi alterado ao mesmo tempo por outra pessoa da equipe, acrescenta *porque o documento foi alterado ao mesmo tempo*). A nota vai só ao Ponte do mesmo computador; daí em diante, é uma nota comum e acompanha a equipe ou a pasta compartilhada, se você usa uma delas.

**Importações recentes.** Ao clicar no ícone da extensão, a janelinha lista **Importações recentes**: as últimas importações desta sessão do navegador, até 8, com número, assunto, hora e resultado (*Importado*, *Já estava no Ponte* ou *Não concluída*). **Abrir no Ponte** abre o documento na ficha (com o Ponte fechado, a janelinha pede para abri-lo). **Limpar a lista** esvazia a lista. Ela fica só na memória de sessão do navegador: some ao fechar o navegador, não é enviada a lugar nenhum e guarda apenas número, assunto, hora e resultado, nunca o texto do documento nem a nota.

**Limites de uma importação:** 500 KB de texto, até 10 PDFs, 8 MB por PDF e 16 MB de PDFs no total. O que passar disso é avisado; o texto da página é importado mesmo assim.

### 5.5 Registros manuais

Para o que não está no SIGADOC. Clique em **Novo ▸ Registro manual…** (ou **Criar registro manual…** na tela inicial) e preencha:

| Campo | Exemplo |
|---|---|
| Tipo | *Memorando ou comunicação interna*, *Ligação telefônica*, *E-mail recebido*, *Ofício ou documento em papel*, *Reunião ou despacho verbal*, *Outro* |
| Título | `Ligação do gabinete sobre a reforma` |
| Origem (de quem, de onde) | `Gabinete do Secretário` |
| Data do documento | `03/11/2026` |
| Texto | o que foi pedido, decidido ou recebido |

Ao salvar, o registro recebe o número `MANUAL-ano/sequência`, que nunca se confunde com um número do SIGADOC, e aparece com a etiqueta âmbar **Manual** na lista, na ficha e nas tarefas. E-mails importados (por arquivo ou pela conta) têm numeração própria, `EMAIL-ano/sequência`, e a etiqueta **E-mail**; os importados pelas versões 0.22 e 0.23 recebem o número novo na primeira abertura da 0.23.2, quando o acervo é usado sem equipe (em equipe mantêm o número antigo, com a etiqueta **E-mail**). Tarefas, notas, minutas, anexos, análise por IA, Lixeira e compartilhamento com a equipe funcionam como em qualquer documento. **Editar registro…** salva uma nova versão; as anteriores ficam em Mais ▸ Versões. Para guardar o arquivo original (o e-mail, a foto do papel), use **Documento ▸ Anexos**.

Em equipe, o número é dado pelo computador principal. Se ele estiver fora de alcance, o registro fica como "pendente" até a próxima sincronização. Enquanto o registro não foi enviado, o número aparece como **Número provisório** e pode mudar ao sincronizar ([8.6](#86-registro-manual-que-muda-de-número-ao-sincronizar)).

**E-mails salvos como arquivo.** Um e-mail pode entrar pronto, sem digitar: salve-o como `.eml` (no Gmail, abra a mensagem ▸ ⋮ ▸ **Mostrar original** ▸ **Baixar original**; no Outlook, **Salvar como**) e use **Novo ▸ Importar e-mail de um arquivo (.eml)…** ou **Ajustes ▸ E-mail ▸ Importar um e-mail salvo em arquivo (.eml)…**. O Ponte lê o arquivo neste computador (nada é lido da sua conta de e-mail) e cria um registro manual do tipo *E-mail recebido* com remetente, destinatários, data e assunto no texto, o corpo da mensagem (texto simples, ou o HTML convertido) e os arquivos anexados como **Anexos** do registro. Imagens embutidas sem nome e partes ilegíveis são deixadas de fora, com aviso. O mesmo e-mail importado duas vezes é reconhecido pelo identificador da mensagem e não é duplicado. Nos modelos de trabalho, um `.eml` anexado a um exemplo tem o texto extraído só com assunto e corpo, sem endereços.

**Direto da conta de e-mail (IMAP).** **Novo ▸ Importar da conta de e-mail…** abre uma janela com a lista de mensagens da última conta, pasta e filtro usados, para marcar e importar; **Trocar pasta ou conta…** leva à configuração completa. Na lista de documentos, um e-mail aparece pelo endereço e nome do remetente, com a data em que foi importado. **Ajustes ▸ E-mail** traz essa configuração dentro da página, sem janela à parte: as suas contas, a pasta e o filtro e a lista de mensagens. Cadastre uma (nome, servidor, usuário e **senha de app**; para o Gmail pessoal, ative a verificação em duas etapas e crie a senha em Conta Google ▸ Segurança ▸ Senhas de app: a senha normal não funciona). A senha fica selada só neste computador, e só se você marcar "Lembrar"; sem marcar, é pedida a cada sessão. Conecte, escolha a pasta (a Caixa de entrada, **Com estrela** ou um marcador do Gmail, que aparece como pasta) e o filtro (Todas, Com estrela, Não lidas), liste as cem mais recentes, marque as que quer e clique em **Importar**. Cada mensagem vira o mesmo registro manual do `.eml`, com anexos; as já importadas aparecem indicadas e não se repetem. O Ponte só lê: nada é marcado como lido, movido ou apagado. A conexão é cifrada (TLS) e vai direto ao servidor de e-mail; nada passa por terceiros. Pode haver várias contas.

Uma conversa do WhatsApp também vira registro manual: veja [5.8](#58-conversas-do-whatsapp).

### 5.6 Anexos

Arquivos do seu computador podem ser juntados a um **documento** (Documento ▸ Anexos), a uma **tarefa** (na ficha dela) ou a um **atendimento** (na ficha dele). Tarefa e atendimento precisam estar salvos antes. Clique em **Anexar arquivo…** e escolha o arquivo. Ele passa a fazer parte do acervo, cifrado, e aparece para a equipe. Também dá para **arrastar** arquivos do Explorador de Arquivos do Windows e soltá-los sobre a janela do Ponte, vários de uma vez, desde que haja um único bloco **Anexos** na tela (veja abaixo).

| Regra | Valor |
|---|---|
| Tamanho | até 8 MB por arquivo |
| Quantidade | até 20 por documento, tarefa ou atendimento |
| Tipos aceitos | PDF, Word, Excel, PowerPoint, OpenDocument, texto (.txt, .rtf, .csv), imagens (.png, .jpg, .gif, .bmp, .tif) e e-mails (.eml, .msg) |
| Recusados | programas, scripts, atalhos, arquivos compactados (.zip, .rar) e Office com macros (.docm, .xlsm) |

O tipo é conferido também pelo conteúdo, não só pela extensão. Quando um arquivo é recusado, a mensagem diz o motivo e o que fazer, por exemplo: *"O arquivo tem 12,4 MB; o limite é 8 MB. Para reduzir: salve o PDF com compressão… ou divida o documento em partes"*.

**Arrastar e soltar.** Vale o mesmo limite do botão (8 MB por arquivo, 20 por item) e os mesmos tipos aceitos e recusados; cada arquivo é conferido e o aviso resume quantos foram anexados e por que algum foi recusado. **Pastas são recusadas**: solte os arquivos. Se os arquivos passam do limite de 20, os que sobram ficam de fora, com aviso. O Windows não informa em que ponto da janela o arquivo foi solto, então só um bloco **Anexos** na tela pode receber: com dois ou mais blocos **Anexos** visíveis ao mesmo tempo, o Ponte pede para usar **Anexar arquivo…** do bloco desejado.

Cada anexo tem uma **descrição** opcional e os botões **Ler no Ponte** (PDF) ou **Abrir** (demais tipos, no programa padrão do Windows, a partir de uma cópia temporária apagada ao fechar o Ponte) e **Salvar como…**. Para excluir: em documentos e tarefas, **Excluir…** manda para a Lixeira; em atendimentos, **Apagar de vez…** apaga definitivamente, com confirmação, porque atendimentos não têm Lixeira.

### 5.7 Imprimir ou salvar a ficha

Para levar a ficha de um documento para uma reunião, um processo em papel ou um PDF: no alto da ficha, **⋯ ▸ Imprimir ou salvar a ficha…**. O Ponte pergunta onde guardar o arquivo (o nome sugerido é `Ficha ORG-OFI-2026_00431.html`, com o número do documento), cria **uma página** (arquivo `.html`) e a abre no navegador. De lá, imprima com **Ctrl+P** ou escolha **Salvar como PDF** no lugar da impressora.

**A página traz:** número, título, origem e datas; **Dados do documento**; a **Análise** por IA, com o aviso *Análise feita com apoio de IA. Confira na fonte.* (e, se for o caso, o aviso de que ela é anterior às últimas alterações); as **Tarefas** e os **Atendimentos** do documento; a **Nota**, como está na tela; o texto do documento; **Arquivos e anexos** (só a lista, com os tamanhos) e o **Histórico de tramitação**.

**A página não traz:** os arquivos em si (os PDFs importados e os anexos continuam no Ponte) nem a **minuta**.

Se a nota na tela ainda não foi salva, a página sai com o texto que está na tela, e o aviso do Ponte diz que ela não foi salva no Ponte.

**Atenção:** a página salva é uma **cópia fora do acervo protegido**: quem abrir o arquivo lê o conteúdo, sem a proteção da sua conta do Windows. Guarde-a, ou apague-a, com o mesmo cuidado que teria com o próprio documento, e não a deixe em pasta que outras pessoas leem sem necessidade.

### 5.8 Conversas do WhatsApp

Uma conversa do WhatsApp pode ficar guardada no Ponte, junto dos documentos, com tarefas e notas. O registro é do tipo **Conversa do WhatsApp** e leva a etiqueta **WhatsApp** na lista. São conversas com outras pessoas: guarde só o que o trabalho exige.

**Primeira forma: copiar e colar (não precisa da extensão).**

1. No WhatsApp (no navegador, no aplicativo do computador ou no celular), selecione as mensagens e copie. Se copiou no celular, leve o texto ao computador, por exemplo enviando-o a você mesmo.
2. No Ponte, **Novo ▸ Registro manual…** e, na janela, **Colar conversa do WhatsApp**.
3. Cole (Ctrl+V) em **Mensagens copiadas**. O Ponte mostra a prévia: quantas mensagens leu, o período, os participantes e a primeira e a última mensagem. Se não encontrar mensagens, diz isso e nada é criado.
4. Se quiser, ajuste **Conversa com** (nome da pessoa ou do grupo) e o **Título** (sugerido como "Conversa com <nome> — data da última mensagem"; pelo menos 3 caracteres).
5. **Criar registro**.

**Pelo arquivo da conversa (.txt).** Na mesma janela, **Colar conversa do WhatsApp**, o botão **Importar arquivo de conversa (.txt)…** lê o arquivo gerado pelo WhatsApp em **Exportar conversa ▸ Sem mídia**, no Android ou no iPhone. Leve o arquivo ao computador, clique no botão e escolha o `.txt`; o resto segue como na colagem (prévia, **Conversa com**, **Título**, **Criar registro**).

- Se o WhatsApp entregar um **`.zip`**, extraia-o antes e escolha o `.txt` de dentro; o Ponte diz *Este arquivo é um .zip. Extraia-o e escolha o arquivo .txt que está dentro dele.*
- O arquivo precisa estar em **UTF-8**. Se não estiver, o Ponte avisa (*O arquivo não está em UTF-8…*): abra-o no Bloco de Notas, salve como UTF-8 e escolha-o de novo.
- Valem os mesmos limites do texto colado: até 500 mensagens e 500 KB. Se passar, o Ponte diz *O arquivo passa do limite de um registro (500 KB). Exporte a conversa em partes menores.*
- A mesma conversa não é importada duas vezes (veja **Repetição**, abaixo).
- Um arquivo exportado com as datas em **mês/dia** (celular com o WhatsApp em inglês) é **recusado**, com a instrução: *Esta conversa parece ter sido exportada com datas no formato mês/dia (celular em inglês). Mude o idioma do WhatsApp para português e exporte de novo, ou cole pelo WhatsApp Web.*
- **Limite conhecido:** um iPhone em inglês não é detectado, e as datas podem sair trocadas. Confira a prévia.

**Segunda forma: pela extensão (0.4.0), no WhatsApp Web.** O recurso vem desligado. Para ligar, uma única vez: clique no ícone da extensão ▸ **Usar no WhatsApp Web**, aceite a pergunta do Chrome (acesso a web.whatsapp.com). Com a extensão 0.4.1 o painel abre sozinho na página já aberta; com a 0.4.0, recarregue a página do WhatsApp Web. A página ganha o botão **Guardar no Ponte** (na 0.4.0, menor, escrito **Ponte**), no canto inferior esquerdo, que abre o painel **Guardar no Ponte**. Então:

1. Arraste o mouse sobre as mensagens e clique em **Trecho selecionado**; ou clique em **Mensagens visíveis na tela**.
2. Confira a prévia (quantidade de mensagens, período, fotos, primeira e última mensagem) e ajuste **Título** e **Conversa com**. **Nota ou prioridade** permite juntar uma nota ([5.4](#54-importar-de-novo-o-mesmo-documento)).
3. Se quiser, junte arquivos baixados do WhatsApp (PDF, Word…): solte-os sobre o painel ou use **Escolher arquivo…**. As fotos das mensagens escolhidas vão sozinhas.
4. **Enviar ao Ponte**. O painel diz *Guardado no Ponte.* e oferece **Abrir no Ponte** e **Guardar outra conversa**.

Se a página não for reconhecida (*O Ponte não reconheceu esta página do WhatsApp Web*), use **Colar mensagens copiadas**, no painel. Para desligar, ícone da extensão ▸ **Desligar**, que retira a permissão.

**O que o registro guarda.** Número `MANUAL-ano/sequência` e uma tarefa de triagem, como todo registro manual. O texto tem uma linha por mensagem, `[dd/mm/aaaa hh:mm] Nome: mensagem`; as linhas seguintes da mesma mensagem ficam recuadas em quatro espaços, para que uma linha dentro de uma mensagem nunca passe por mensagem de outra pessoa (mensagens do sistema do WhatsApp saem como `[dd/mm/aaaa hh:mm] — texto`). Na ficha, **Dados do documento** traz **Conversa com**, **Período**, **Mensagens** e **Origem** (*Extensão do navegador* ou *Colado no Ponte*). Fotos e arquivos ficam em **Anexos**. Acompanha a equipe ou a pasta compartilhada como qualquer registro manual.

**Limites e cuidados:**

| Regra | Valor |
|---|---|
| Mensagens e texto | até 500 mensagens e 500 KB de texto por registro |
| Arquivos | até 8 MB cada, 10 por envio pelo painel, 16 MB juntos; o registro aceita até 20 anexos ([5.6](#56-anexos)) |
| Sem legenda | fotos e arquivos sem legenda entram sem o nome do autor; se a data não puder ser conhecida com certeza, entram como `[sem data]`, e o painel avisa |
| Arquivos da página | PDF, Word etc. não são lidos da página: baixe-os no WhatsApp e solte-os no painel, ou junte-os depois em **Anexos**. As fotos das mensagens escolhidas são lidas |
| Repetição | a mesma seleção enviada duas vezes pelo painel, ou o mesmo texto colado duas vezes (ou o mesmo arquivo importado duas vezes), com o mesmo **Conversa com**, não duplica (os arquivos de uma conversa que já existia não são juntados de novo). Uma conversa guardada pelo painel e depois colada da cópia do WhatsApp pode ficar duas vezes, porque os dois textos não são idênticos |
| Lixeira | se a mesma conversa foi guardada antes e está na Lixeira, o Ponte avisa; restaure-a em **Ajustes ▸ Lixeira** |

**O que a extensão não faz.** Lê só as mensagens escolhidas, só quando você clica (nada em segundo plano, ao abrir a página ou ao rolar). Não lê outras conversas nem contatos, não envia, altera nem apaga nada no WhatsApp e fica desligada até você ligar. O que você escolheu só sai da página em **Enviar ao Ponte** e vai somente ao Ponte deste computador ([10.6](#106-o-que-sai-do-computador)).

---

## 6. Tarefas e prazos

Cada documento importado recebe uma tarefa de triagem. Você cria outras no Resumo do documento (**Nova tarefa**) ou na área **Tarefas**.

### 6.1 A área Tarefas

O alto traz a busca e o botão **Nova tarefa**. A lista fica à esquerda, agrupada em ATRASADAS, PARA HOJE, PRÓXIMAS, SEM PRAZO e CONCLUÍDAS. O círculo à esquerda de cada tarefa a conclui (ou a reabre, se já concluída). Clicar na tarefa abre os dados num painel à direita, com **Salvar**, **Concluir**, **Cancelar** e **Excluir…** embaixo.

- **A área abre com todas as tarefas**, qualquer que seja o documento selecionado em Documentos. Para ver só as de um documento, use **Ver todas** no card Tarefas da ficha dele, ou **Só as de ORG-OFI-2026/00042** no fim da fileira de visões. Enquanto a lista está restrita, uma faixa diz *Mostrando só as tarefas de ORG-OFI-2026/00042 — Pedido de revisão de materiais de treinamento*, com **Ver todas** para voltar a tudo.
- **Ordenar:** à direita das visões, *Prazo*, *Prioridade*, *Documento* ou *Mais recentes* (dentro de cada grupo, as registradas por último no acervo primeiro; as recebidas pela sincronização podem seguir a ordem do acervo de onde vieram).
- **Lista vazia:** a área diz por quê (por exemplo, nenhuma tarefa na visão escolhida ou na busca).
- **Visões:** *Todas*, *Hoje*, *Próximos 7 dias*, *Atrasadas* e, em **Mais ▾**, *Prontas para fazer* (pendentes sem nenhuma tarefa anterior em aberto), *A triar*, *Aguardando*, *Para começar* (abertas cujo início planejado já chegou, ou com lembrete antigo vencido) e *Sem prazo*. A caixa **Ainda não planejadas**, junto das visões, mostra só as tarefas sem horário de trabalho ([6.8](#68-planejar-o-trabalho)).
- **Filtros.** Ao lado de **Categorias** e **Projeto**, escolha o **Responsável**, a **Prioridade** e a **Situação** (*Pendente*, *Em análise* ou *Aguardando*). Os filtros se combinam entre si e com os demais. **Minhas tarefas** aparece quando o seu nome (o de **Ajustes**) é o responsável de alguma tarefa e mostra só essas. **Limpar filtros** tira todos de uma vez.
- **O que o Ponte lembra.** A visão escolhida e os filtros ficam guardados neste computador e voltam quando o Ponte é reaberto. Se uma categoria, um projeto ou um responsável deixar de existir, o filtro correspondente é descartado sem aviso. Abrir uma tarefa a partir de outra área (a ficha, um projeto, a tela Hoje, **Ctrl+K**) desliga, só naquela sessão, o filtro, a busca ou a visão que a esconderia; a sua escolha guardada volta na próxima abertura. Clicar numa tarefa da própria lista não muda nada.
- **Mostrar concluídas** inclui as já concluídas na lista.
- **Tarefa sem documento.** Na área **Tarefas**, **Nova tarefa** (ou **Ctrl+N**) cria uma tarefa que não pertence a nenhum documento; na lista ela aparece como **Sem documento**. Com a lista filtrada por um documento (faixa "Mostrando só as tarefas de…"), a tarefa nova é dele. No painel da tarefa, **Vincular a um documento…** abre uma busca por número, assunto ou texto; depois, **Trocar de documento…** e **Desvincular do documento** mudam ou desfazem o vínculo. A tarefa é a mesma o tempo todo: anexos, lista de providências e histórico ficam com ela.
- O painel da tarefa mostra o número e o assunto do documento a que ela pertence.

### 6.2 Os campos

| Campo | Opções ou exemplo |
|---|---|
| Título | `Responder ao ofício` |
| Responsável | `FULANA`, ou o botão **Eu** |
| Ação | *Triar*, *Examinar*, *Tomar ciência*, *Baixar documento*, *Responder*, *Encaminhar*, *Pedir complementação*, *Acompanhar* |
| Situação | *Pendente*, *Em análise*, *Aguardando*, *Concluída* |
| Prioridade | *Baixa*, *Normal*, *Alta*, *Urgente* |
| Prazo | `13/11/2026` |
| **Planejamento** | **Início** e **Fim** (data como o prazo, hora opcional: 09:00 e 18:00 em branco) e **Estimativa em dias**: quando você vai trabalhar, separado do prazo ([6.8](#68-planejar-o-trabalho)) |
| **Avisos antes do início planejado** | *No início*, *1 dia antes*, *7 dias antes*; avisos de versões anteriores aparecem com *(antigo)* ([6.6](#66-lembretes-de-prazos)) |
| **Tarefa pai** | a lista **Sem tarefa pai** faz desta uma subtarefa ([6.8](#68-planejar-o-trabalho)) |
| Observações | texto livre |
| **Categorias** | palavras suas para organizar, como *Urgente* ou *Jurídico*; até 10 por tarefa ([6.7](#67-categorias)) |
| **Anexos** | arquivos seus ligados à tarefa ([5.6](#56-anexos)) |
| **De onde veio o prazo** | logo abaixo do prazo, quando há prazo (ex.: *art. 5º do ofício*) |
| **Mais detalhes** | como foi concluída (ex.: número do ofício de resposta e data de envio), lista de etapas, dependências; um lembrete antigo aparece aqui, com **Apagar lembrete** |

### 6.3 Regras que vale conhecer

- **Concluir** e reabrir ficam na própria lista, no círculo à esquerda da tarefa. Concluir uma tarefa não registra nada no SIGADOC. Logo após concluir, o aviso do canto inferior direito traz **Desfazer**, por alguns segundos, que reabre a tarefa.
- **Sem sair da tarefa:** na ficha, **Consultar documento** abre o texto e os PDFs numa janela por cima, só para leitura. **Ir para o documento** abre a ficha completa, com **Voltar à tarefa** no alto.
- **Alterações não salvas:** com uma tarefa em edição e alterações não salvas, ao clicar em outro lugar o Ponte pergunta: **Salvar e continuar**, **Descartar alterações** ou **Voltar à tarefa**. Se a tarefa foi alterada em outro lugar depois que você a abriu (outro computador, o celular ou outra tela, mesmo com o seu nome), nada é gravado por cima: a pergunta diz o que mudou lá e oferece **Juntar e revisar** (a ficha traz o que mudou lá nos campos que você não mexeu e mantém o que você digitou; o que mudou nos dois lados é nomeado) ou **Descartar as minhas** (fica a versão de lá). A ficha oferece o mesmo: **Juntar as duas versões** ou **Ficar com a versão de lá**.
- **Juntados seguem o principal:** concluir a última tarefa aberta de um documento principal conclui também as tarefas abertas dos documentos juntados a ele, cada uma com a anotação *"Concluída automaticamente: o documento principal X foi concluído"*. A mensagem lista o que foi concluído. Reabrir o principal não reabre as peças.

### 6.4 Dependências entre tarefas

Uma tarefa pode depender de outras ("só posso responder depois de receber o parecer"). Marque em **Mais detalhes ▸ Depende de outras tarefas**; o campo **Filtrar tarefas pelo título** acha a tarefa sem rolar, e as já marcadas ficam no alto. No celular, ao editar uma tarefa, em **Depende de**, **Escolher tarefas…** abre **Escolher tarefas**: marque várias, use **Buscar tarefa** e **Confirmar**; as concluídas aparecem com **· Concluída**. Tarefas que criariam ciclo não são oferecidas; o núcleo ainda recusa escolhas inválidas e o formulário mostra o motivo. Essa escolha não está em **Nova tarefa**.

| O que você vê | O que significa |
|---|---|
| Tarefa recuada na lista, depois das que ela espera | ela depende de outras |
| `⛓ 1 de 2 anterior(es) em aberto` (âmbar) | quantas das tarefas anteriores ainda faltam; passe o mouse para a lista |
| `⛓ 2 anterior(es) concluída(s)` (verde) | já pode ser feita |
| `↳ depende de:` seguido de botões `○ A`, `⚠ B`, `✓ C` | as tarefas anteriores e a situação de cada uma: aberta, atrasada, concluída. Clicar abre a tarefa |
| `↱ libera:` seguido de botões | as tarefas que esperam por esta |
| barra âmbar ou azul à esquerda de um cartão | com uma tarefa aberta na ficha: âmbar marca as anteriores dela, azul as que dependem dela |

Enquanto houver tarefa anterior em aberto, concluir fica desabilitado, com a dica *"Conclua antes: A, B"*. O Ponte não deixa formar ciclos: as opções que criariam um aparecem desabilitadas e explicadas.

**Na Semana** ([6.8](#68-planejar-o-trabalho)), quando a tarefa anterior e a que depende dela têm horário na semana mostrada, uma seta liga o fim de uma ao começo da outra (mais fina e clara se a anterior já foi concluída). Se a que depende começa antes de a anterior terminar, a seta fica vermelha e o bloco mostra *⚠ começa antes de terminar A*: é hora de reagendar. Se a anterior está em outra semana, ainda sem horário ou concluída, o bloco mostra uma linha por tarefa anterior: *↳ depende de: A (sem horário)*, *(planejada em dd/mm)* ou *(concluída)*. Clicar abre a tarefa anterior, para planejá-la. Subtarefas não ganham seta: a tarefa pai é outra coisa.

### 6.5 Ações em lote

Para concluir, mudar o prazo, o responsável ou a prioridade, ou excluir várias tarefas de uma vez, use o modo de seleção da área **Tarefas**.

1. Clique em **Selecionar**, ao lado da busca. O botão fica desabilitado enquanto a tarefa aberta no painel tem alterações sem salvar; uma tarefa aberta e sem alterações é fechada.
2. Em cada linha, o círculo de concluir vira um quadrado: clique nele para marcar ou desmarcar a tarefa. Uma faixa sob os filtros diz quantas estão selecionadas e traz **Selecionar todas as visíveis** (ou **Ctrl+A**, quando nenhuma caixa de texto está em uso), **Limpar seleção** e **Sair da seleção** (ou **Esc**). Só as tarefas que aparecem na lista podem ficar selecionadas: se a busca ou a visão as esconde, elas saem da seleção.
3. Com ao menos uma marcada, uma barra aparece embaixo, com **Concluir**, **Prazo…**, **Responsável…**, **Prioridade…**, **Adicionar categoria…**, **Remover categoria…** e **Excluir…**.
4. Cada botão pergunta antes de agir, com o número de tarefas, e tem **Cancelar**:

| Botão | Pergunta | Confirmação |
|---|---|---|
| **Concluir** | *Concluir N tarefas?* | **Concluir** |
| **Prazo…** | uma data (digitada ou do calendário) ou **Sem prazo** | **Mudar prazo** (ou **Tirar prazo**) |
| **Responsável…** | o nome, **Eu** ou **Sem responsável** | **Atribuir** (ou **Tirar responsável**) |
| **Prioridade…** | *Baixa*, *Normal*, *Alta* ou *Urgente* | **Mudar prioridade** |
| **Adicionar categoria…** | uma categoria da lista (as arquivadas não aparecem); quem já a tem ou já está com 10 categorias fica como está, e a linha de resultado conta as que estavam com 10 | **Adicionar** |
| **Remover categoria…** | uma das categorias que as tarefas selecionadas têm; as que não a têm ficam como estão | **Remover** |
| **Excluir…** | *Excluir N tarefas? Elas vão para a Lixeira.* (desabilitado enquanto outra operação, como a sincronização, está em andamento) | **Excluir** |

Os botões de confirmação só ficam ativos quando a escolha está completa. Mudar a seleção fecha a pergunta aberta.

**O que fica de fora.** Cada tarefa passa pelas mesmas regras de uma alteração feita uma a uma. As que não podem receber a ação ficam como estão, e a linha de resultado diz quais e por quê:

| Motivo mostrado | Quando |
|---|---|
| *já está concluída* | ao concluir, a tarefa já estava concluída |
| *depende de uma tarefa em aberto* | ao concluir, falta concluir uma tarefa anterior ([6.4](#64-dependências-entre-tarefas)). Se a anterior também está na seleção, ela é concluída primeiro e a dependente entra em seguida |
| *foi alterada depois da seleção* | alguém (inclusive outro computador) mudou a tarefa entre a seleção e o clique de confirmação |
| *já tem esse prazo / responsável / prioridade* | a tarefa já tinha o valor pedido |
| *está na Lixeira ou não existe mais* | a tarefa foi excluída entre a seleção e a confirmação |

As tarefas que ficaram de fora continuam selecionadas. Ao mudar o prazo, a origem do prazo anotada na tarefa é limpa, porque ela explicava a data antiga.

**O resultado e o Desfazer.** Uma linha embaixo diz o que foi feito (por exemplo, *3 tarefas concluídas.*) e, em seguida, uma linha por motivo, com os títulos das tarefas de fora. Quando concluir a última tarefa de um documento principal conclui também as dos documentos juntados, a linha avisa. **Desfazer** fica na linha por **30 segundos** e devolve as tarefas ao que eram, mexendo só no que a ação mudou; uma tarefa alterada de novo depois da ação em lote é deixada como está, e a linha de resultado do desfazer também diz isso. Tarefas excluídas ficam na **Lixeira** (Ajustes ▸ Lixeira): a linha diz *Estão na Lixeira*, e **Desfazer** as restaura. Nada é enviado ao SIGADOC.

### 6.6 Lembretes de prazos

Uma vez por dia, o Ponte mostra um aviso do Windows com o que pede atenção. O aviso, de título *Prazos de hoje no Ponte*, traz **só as quantidades**, nunca títulos nem números de documentos, porque pode aparecer sobre outras janelas e na tela de bloqueio. Ele conta, com as mesmas regras da área Hoje:

- as tarefas atrasadas e as tarefas para hoje;
- os atendimentos abertos com prazo vencido ou para hoje;
- as tarefas abertas cuja data de lembrete chegou (e que ainda não entraram nas contas acima);
- as reservas de recursos de hoje e as devoluções atrasadas.

Exemplo: *3 tarefas atrasadas, 2 para hoje e 1 atendimento com prazo.* Quando nada vence, não há aviso.

- **Quando:** uma vez por dia, a partir do horário escolhido (9h, de fábrica). Se o Ponte abre depois do horário, o aviso vem cerca de um minuto depois da abertura. Só funciona **enquanto o Ponte está aberto ou minimizado**: fechado, não avisa.
- **Com o Ponte na frente:** o aviso do Windows não é mostrado, e a mesma frase aparece no aviso do canto inferior direito da janela.
- **Clicar no aviso do Windows** traz o Ponte para a frente, em **Hoje**. Se há algo sem salvar, o Ponte pergunta antes de sair da tela, como sempre.
- **Ajustes ▸ Lembretes** (ligado de fábrica): a caixa **Ativar resumo diário e avisos das tarefas** liga e desliga os dois (o resumo diário e os avisos de cada tarefa, abaixo); **Horário do resumo diário** escolhe hora e minuto (de 5 em 5 minutos); **Mostrar um aviso de teste** mostra o aviso na hora, com números de exemplo, sem relação com o seu acervo.
- **Se nada aparecer:** abra *Configurações do Windows ▸ Sistema ▸ Notificações* e confira que as notificações do Ponte, e o modo Não perturbe ou Assistente de foco, permitem o aviso.
- **Privacidade:** o aviso é montado no computador, com contagens; nada é enviado a lugar nenhum. A escolha de ligar, o horário e o último dia avisado ficam num arquivo pequeno da pasta de dados (`lembretes.txt`), sem nada do acervo.

**Avisos de cada tarefa.** Além do resumo diário, uma tarefa pode avisar antes de começar. No painel da tarefa, em **Avisos antes do início planejado**, marque um ou mais entre **No início**, **1 dia antes** e **7 dias antes**. Avisos de versões anteriores (15 min, 1 hora) continuam valendo e aparecem com *(antigo)*.

- **A partir de quando contam:** do **Início** do horário de trabalho ([6.8](#68-planejar-o-trabalho)); sem horário de trabalho, das 9h do dia do **Prazo**. Tarefa sem horário e sem prazo não tem de onde contar. Tarefa concluída não avisa.
- **O que aparece:** uma notificação do Windows, *Lembrete do Ponte*, com a frase *Há tarefas com aviso agendado. Abra Hoje para conferir ou adiar.* Com o Ponte na frente, a frase aparece no aviso do canto da janela. **O título da tarefa não vai na notificação**, de propósito: ela pode ficar visível sobre outras janelas e na tela de bloqueio. Os títulos aparecem em **Hoje**, no card **Avisos agendados**, onde cada tarefa tem **Adiar 10 min** e **Dispensar aviso**; um clique no título abre a tarefa.
- **Avisos perdidos:** ao reabrir, **Hoje ▸ Avisos agendados** mostra em **Perdidos enquanto o Ponte estava fechado** o título e o horário previsto dos avisos dos últimos 7 dias (até 100). **Dispensar aviso** impede que volte, mesmo após reiniciar; concluir a tarefa também o remove. Na primeira execução após atualizar, avisos antigos não são recuperados. Pode aparecer até uma notificação genérica do Windows, sem títulos: *N avisos de tarefas passaram com o Ponte fechado. Abra Hoje para conferir.* O formulário orienta: “O aviso aparece com o Ponte aberto; se perdido, aparece em Hoje ao reabrir. Ative “Ativar resumo diário e avisos das tarefas” em Ajustes ▸ Lembretes de prazos.”
- **Privacidade:** o registro do que já foi avisado fica só neste computador, cifrado (`avisos-individuais.bin`), fora do acervo e sem seguir para a equipe ou para a pasta compartilhada.
- **No celular** (Ponte de bolso 0.17.0): os mesmos tempos (**No início**, **1 dia antes**, **7 dias antes**), como notificação do Android com o botão **Adiar 10 min**. Exigem a permissão de notificações; sem ela o aplicativo avisa na própria tarefa. A notificação também não traz o título.

---

### 6.7 Categorias

Uma **categoria** é uma palavra que você escolhe para organizar o trabalho, como *Urgente*, *Jurídico* ou *Aguardando resposta*. A lista é uma só, para as tarefas e para os documentos, e cada tarefa ou documento pode ter várias (no máximo 10).

- **Criar e gerenciar:** **Ajustes ▸ Categorias** (ou **Gerenciar categorias…**, no seletor). **Nova categoria** pede o nome (1 a 40 letras, sem repetir outro, mesmo que mude só maiúsculas ou acentos) e deixa escolher entre dez cores; a lista pode ter até 100. Cada linha mostra quantas tarefas e quantos documentos usam a categoria e tem **Renomear**, **Cor**, **Arquivar** e **Mover para a Lixeira…**. **Arquivar** tira a categoria das ofertas para novos itens, mas quem já a tem continua com ela; as arquivadas ficam num grupo à parte, com **Desarquivar**. **Mover para a Lixeira…** (desde a 0.54.0) pergunta antes e diz em quantas tarefas e documentos a categoria deixa de aparecer; se for restaurada, volta a aparecer neles. Só ao ser apagada de vez, na Lixeira, ela sai das tarefas e dos documentos ([10.4](#104-lixeira)); as tarefas e os documentos continuam.
- **Numa tarefa:** no painel da tarefa, **Categorias** mostra as escolhidas e **+ Categoria**, que abre a lista para marcar, com uma caixa de busca. Se o que você digitou não existe, aparece **Criar “texto”**, que cria e já marca. Clicar numa categoria escolhida a tira. Faz parte da tarefa: vale ao **Salvar** e some ao **Cancelar**.
- **Num documento:** na ficha, aba **Resumo**, abra **Contexto de trabalho**: **Categorias** funciona do mesmo modo e é salva junto com o resto do contexto, em **Salvar contexto**. Pôr ou tirar uma categoria não deixa a análise da IA desatualizada, e as categorias não vão à IA.
- **Filtrar:** em **Tarefas**, o botão **Categorias** ao lado das visões; em **Documentos**, **Filtros ▸ Categorias**. Mostra o que tem **qualquer uma** das marcadas; **Sem categoria** mostra o que não tem nenhuma.
- **Nas listas:** cada tarefa mostra até 3 categorias e cada documento até 2, com **+N** para as demais (o mouse sobre o **+N** lista as outras). Na busca geral e em **Hoje**, as linhas de tarefas (e, na busca, as de documentos) mostram até 2.
- **Em várias tarefas:** em **Selecionar**, **Adicionar categoria…** e **Remover categoria…** agem em todas as tarefas marcadas, com **Desfazer** ([6.5](#65-ações-em-lote)).
- **Em equipe:** com computador principal ou pasta compartilhada, a lista de categorias é a mesma para todos, e o que se cria, renomeia, arquiva ou apaga chega a todos na próxima sincronização.
- **Formato:** as categorias mudaram o formato do acervo (17) e o da pasta compartilhada (5). Veja [6.11](#611-atualizar-entre-versões-formato-do-acervo).

### 6.8 Planejar o trabalho

O **Prazo** é a data em que a entrega vence. O **horário de trabalho** é quando você pretende fazer. São coisas separadas: marcar ou mudar o horário **não altera o prazo**.

- **Planejamento na tarefa.** No painel da tarefa, o bloco **Planejamento** tem **Início**, **Fim** e **Estimativa em dias** (0 = sem estimativa). Início e fim se escolhem como o prazo (caixa `dd/mm/aaaa`, calendário e **Hoje**), com hora opcional: em branco, 09:00 no início e 18:00 no fim. Com início e estimativa e o fim vazio, o Ponte propõe o fim, em dias úteis. **Previsto:** uma tarefa aberta com **Estimativa em dias**, sem início e fim, que depende de tarefas planejadas ganha um período **previsto**: começa logo depois do fim da última anterior (às 09:00 do dia útil seguinte, se ela termina às 18:00 ou num fim de semana) e dura a estimativa em **dias úteis** (segunda a sexta; feriados não entram). Funciona em cadeia e acompanha as mudanças das anteriores. Aparece na **Semana** e no **Calendário** com *⇢* e *(previsto)*, e no painel da tarefa como *Previsto: … (depois de …)*, com **Fixar este período**, que preenche início e fim (depois, **Salvar**). Só o período fixado gera avisos e vai para o celular. **Feriados:** a previsão e o fim proposto pulam também os feriados nacionais (1/1, Carnaval, Sexta-feira Santa, 21/4, 1/5, Corpus Christi, 7/9, 12/10, 2/11, 15/11, 20/11 e 25/12); a Semana e o Calendário mostram o nome do feriado no dia. Em **Ajustes ▸ Feriados**, escolha o **Estado** para contar também os feriados estaduais (a lista do estado aparece embaixo) e cadastre em **Outros dias sem expediente** o feriado da cidade, um recesso ou um ponto facultativo; marcando **Todo ano**, vale o dia e o mês de todos os anos. Esses dias ficam no acervo e valem para todos os computadores e celulares que o sincronizam (veja *Feriados do acervo*, abaixo). **Entregas em risco:** no alto de **Hoje** (aberta na Lista, recolhida acima do Calendário), aparecem as tarefas abertas com prazo que não vão caber nele: *fim planejado dd/mm passa do prazo dd/mm*; *previsto até dd/mm, depois do prazo dd/mm · por causa de <etapa>* (a etapa anterior que termina por último); ou, quando o Ponte não consegue calcular, *sem previsão: falta planejar <etapa>* ou *falta estimar <etapa>*. Clicar abre **a etapa que precisa de atenção**, não a entrega. No celular, o mesmo aparece num cartão no alto de **Hoje**, com até 3 linhas e **ver todas**. Se o fim passa do prazo, o painel avisa, sem impedir de salvar. Ficam gravados como `AAAA-MM-DDTHH:MM`, são horários deste computador, e o fim precisa ser depois do início. Os dois vêm juntos ou nenhum dos dois. Um fim à meia-noite não ocupa o dia seguinte. 
  **Efeito desta mudança.** Enquanto você mexe no planejamento da tarefa (início, fim, estimativa, tarefa pai ou o que ela espera), o formulário mostra, antes de salvar, o bloco **Efeito desta mudança (ainda não salva)**, quando a mudança altera alguma coisa: uma linha por tarefa cuja previsão muda (*título: previsto dd/mm – dd/mm → previsto dd/mm – dd/mm*, ou *sem previsão*; até 4, depois *e mais N tarefas*), *⚠ Entra em risco: título — motivo* (até 3, depois *e mais N*) e *Sai do risco: título* (até 3). É só uma simulação do reagendamento: não grava nada e não impede de salvar; **Cancelar** descarta junto com a mudança.
- **Subtarefas.** Na lista **Sem tarefa pai**, escolha a tarefa a que esta pertence. A tarefa pai passa a mostrar *Subtarefas: N/M concluídas* e atalhos para abri-las. Uma tarefa não pode ser pai de si mesma, nem de quem é pai dela. A subtarefa é uma tarefa comum, com prazo e situação próprios. No celular, use **Tarefa pai ▸ Escolher tarefa pai…**. (As dependências de [6.4](#64-dependências-entre-tarefas) são outra coisa: dizem o que precisa ser feito antes.)
- **Ainda não planejadas.** Em **Tarefas**, a caixa **Ainda não planejadas** mostra só as tarefas abertas que ainda não têm horário de trabalho (a mesma regra da lista no fim da **Semana**).
- **A semana.** Em **Hoje**, **Semana** mostra os sete dias, de segunda a domingo. Cada dia tem os blocos de trabalho (`09:00–10:30 · título`) e as reservas de recursos, em ordem de horário, e, à parte, em **Prazos de entrega**, as tarefas e os atendimentos que vencem nesse dia. **◀ Semana anterior**, **Próxima semana ▶** e **Esta semana** movem a visão. Clicar numa tarefa abre o painel dela para planejar ou reagendar; clicar numa reserva abre o uso. Setas ligam as tarefas que dependem umas das outras, e uma seta vermelha avisa quando a ordem está invertida ([6.4](#64-dependências-entre-tarefas)). No fim, **Ainda não planejadas** lista as tarefas abertas sem horário, com o prazo e a estimativa. Atalho: **Ctrl+K**, `> semana`, **Planejar a semana**.
- **Repetir uma tarefa ou uma reserva.** Na visão **Semana**, abra **Repetir tarefa ou reserva…**:
  1. Escolha **Tarefa** ou **Reserva** e qual.
  2. Escolha a frequência (**Diária**, **Semanal**, **Mensal** ou **Anual**), **A cada** quantas e as **Ocorrências (inclui a original)**, de 2 a 104. Os intervalos vão até 365 dias, 104 semanas, 24 meses ou 10 anos.
  3. **Conferir próximas ocorrências** mostra a lista (prazo e horário de cada uma) sem gravar nada. Mudar qualquer opção apaga a lista, para você conferir de novo.
  4. **Criar N novas ocorrências** grava todas de uma vez, ou nenhuma.

  Cada data conta a partir da original, sem acumular erro: uma repetição mensal de dia 31 cai no último dia dos meses curtos e volta ao dia 31 quando o mês tem. **A original fica como está.** Ao gerar novamente a mesma repetição, com a mesma original e as mesmas datas, o Ponte reconhece as cópias já criadas. A mensagem informa “N novas ocorrências criadas; M já existiam.” ou “Todas as ocorrências já existiam; nada foi criado.” Dependências e tarefa pai **não são copiadas**. Nas reservas, o Ponte confere de novo se o recurso está livre em cada data; se uma só estiver ocupada, nada é criado e a mensagem diz qual. Repetir é sempre uma ação sua: concluir uma tarefa não cria a próxima.

Duas regras para ter em mente:

- **As cópias são independentes.** Mudar ou cancelar uma não muda as outras, e não há "alterar todas". Para mudar o grupo, edite cada uma.
- **Não está disponível num computador conectado ao computador principal** (cliente da equipe). A mensagem diz *Faça a repetição no computador principal.* Num computador só, no principal e na pasta compartilhada, funciona.

**Feriados do acervo:** o estado e os dias sem expediente (Ajustes ▸ Feriados) ficam no acervo e valem para todos os computadores e celulares que o sincronizam; antes, cada aparelho tinha os seus (`feriados.txt`, agora só uma cópia local). É uma configuração da biblioteca (`library_settings`, chave `holidays`), sincronizada em todos os modos; se dois aparelhos mudarem ao mesmo tempo, vale a mudança aplicada por último, sem tela de conflito. Na primeira abertura, os feriados que já estavam salvos no aparelho passam para o acervo, se ele ainda não tiver os seus.

**Atualizar entre versões** (planejamento, feriados, projetos): veja [6.11](#611-atualizar-entre-versões-formato-do-acervo).

### 6.9 Calendário (.ics)

Para levar a agenda a outro programa (Google Agenda, Outlook, o calendário do celular) ou trazer compromissos para o Ponte, use o card **Calendário (.ics)**, em **Ajustes ▸ Cópia de segurança e exportação**.

- **Exportar calendário…** grava um arquivo `ponte-agenda.ics`, no lugar que você escolher, com as tarefas (o prazo como data; o horário de trabalho, como um bloco à parte) e as reservas de recursos que ainda ocupam o recurso. A caixa **Incluir títulos, finalidades e notas no arquivo exportado** vem **desmarcada**: sem ela, o arquivo diz só *Tarefa reservada*, *Trabalho reservado* e *Recurso reservado*, sem nada do conteúdo.
- **Conferir arquivo de calendário…** lê um `.ics` (até 4 MB e 500 entradas) e mostra as entradas antes de gravar. **Importar esta entrada como tarefa** importa uma, e **Importar todas as N** importa as disponíveis; nada é gravado antes do clique e reimportar não duplica. Os eventos viram tarefas, sem reservar recursos.

**O que isto não é.**

- **Não é sincronização.** O arquivo exportado é uma **cópia de um momento**. O que você mudar no outro calendário **não volta** para o Ponte, e o que mudar no Ponte não chega lá sozinho. Para atualizar, exporte de novo (e o outro programa pode mostrar as entradas antigas em dobro).
- **Importação parcial:** arquivos do Google Agenda e Outlook podem ser importados parcialmente. **Não importadas (N)** é uma lista recolhível com motivos como *repetição: Ponte importaria apenas uma ocorrência* e *fuso horário não suportado*. **Detalhes da importação: …** informa dados descartados, como convidados e alarmes; *informações gerais do calendário ignoradas* indica dados gerais descartados. Horários UTC são convertidos para a hora local; evento de dia inteiro de um dia vira tarefa com aquele prazo, mas eventos de vários dias ficam na lista de não importados. O local vai nas notas como *Local: …*.
- **O arquivo sai do acervo protegido.** Ele é texto aberto, sem cifra, e, com **Incluir títulos…** marcada, leva títulos, finalidades e notas. Guarde-o e envie-o com o mesmo cuidado de uma ficha impressa ([5.7](#57-imprimir-ou-salvar-a-ficha)).

### 6.10 Projetos

Um **projeto** reúne as tarefas de um mesmo objetivo (a organização de uma reunião, a atualização de um quadro) e mostra o andamento sem que ninguém precise anotá-lo: o progresso, os riscos e a linha do tempo são calculados na hora a partir das tarefas. É opcional; uma tarefa sem projeto continua como sempre foi, e cada tarefa pertence a no máximo um projeto.

- **A área Projetos** (**Ctrl+7**, ou **Ctrl+K**, `> projetos`) lista os projetos em cartões, com situação, responsável, barra de progresso (*3 de 8 tarefas concluídas*), **Próximo prazo**, *N atrasadas*, *N em risco* e, quando o término previsto passa da data-alvo, *Data-alvo dd/mm em risco: término previsto dd/mm*. Filtros **Ativos**, **Pausados**, **Concluídos**, **Arquivados** e **Todos**, e busca pelo nome e pelo objetivo. **Novo projeto** pede nome (único no acervo), objetivo, responsável, situação, início e data-alvo.
- **Dentro do projeto**, **Nova tarefa neste projeto** abre o painel de tarefa com o projeto escolhido, e **Incluir tarefas existentes…** traz tarefas em aberto que ainda não estão em nenhum projeto. No painel de qualquer tarefa, a lista **Projeto** troca ou tira o projeto (uma subtarefa nova já vem com o projeto da tarefa pai); em **Tarefas**, o botão **Projeto** filtra a lista e cada linha mostra o nome do projeto. **Arquivar** (e **Reabrir**) tira o projeto da lista de ativos; **Excluir projeto…** nunca apaga as tarefas, que voltam para **Sem projeto**.
- **Tarefas e Linha do tempo.** A visão **Tarefas** separa **Atrasadas**, **Abertas** e **Concluídas** (recolhidas), com **Tirar do projeto** em cada linha. A **Linha do tempo** desenha uma barra por tarefa, nos dias, com os mesmos períodos da [Semana](#68-planejar-o-trabalho): barra cheia é o período planejado, hachurada é o **previsto** pelas dependências e pela estimativa, vermelha termina depois do prazo, apagada é concluída; o losango é o prazo, a linha cheia é hoje, a tracejada é a data-alvo, e as faixas cinza são fins de semana e feriados (**Ajustes ▸ Feriados**). As tarefas sem período planejado ficam listadas embaixo.
- **Em equipe**, a lista de projetos é a mesma para todos, como a de categorias; uma edição feita sobre uma versão antiga do projeto é um conflito (o Ponte oferece **Recarregar**), e um computador cujo principal ainda não guarda projetos avisa para atualizar o principal. O formato do acervo e o dos arquivos estão em [6.11](#611-atualizar-entre-versões-formato-do-acervo).
- **Regras do projeto.** O nome é único no acervo (sem diferenciar maiúsculas e acentos); a situação é *ativo*, *pausado*, *concluído* ou *arquivado*; início e data-alvo são opcionais. Uma subtarefa nova herda o projeto da tarefa-mãe, e mudar depois o projeto da mãe não mexe nas subtarefas. Excluir um projeto o leva para a **Lixeira** (desde a 0.54.0): as tarefas continuam ligadas a ele e voltam a mostrá-lo se ele for restaurado; só quando o projeto é apagado de vez elas ficam sem projeto, na mesma gravação. Nenhuma tarefa é apagada junto. O andamento (tarefas, concluídas, atrasadas, próximo prazo), o risco (entregas em risco e data-alvo ameaçada) e a linha do tempo são calculados na hora a partir das tarefas, nunca gravados. Se dois aparelhos mudarem o mesmo projeto, vale a mudança aplicada por último, ou a tela de conflitos mostra as duas versões quando uma foi feita sobre uma versão antiga; um projeto apagado em outro aparelho não volta por uma edição feita a partir de uma versão antiga dele, e uma tarefa que chegar apontando para um projeto apagado nesse meio-tempo fica sem projeto.
- **Busca e exportação.** **Ctrl+K** e a busca da própria área encontram projetos pelo nome e pelo objetivo. A exportação em CSV ganhou a coluna *Projeto* em `tarefas.csv` e o arquivo `projetos.csv` ([10.5](#105-exportar-dados-csv)).
- **No celular**, **Projetos** fica no seletor da área **Tarefas**, aberto pelo título (Tarefas, Projetos, Atendimentos, Recursos): lista com filtros e busca, projeto aberto com **Tarefas** e **Linha do tempo**, e o campo **Projeto** na tarefa ([`mobile/README.md`](mobile/README.md)).

### 6.11 Atualizar entre versões: formato do acervo

Algumas versões mudam o formato do acervo (o arquivo do Ponte no computador) e o do arquivo da pasta compartilhada. Desde a **0.54.0** o acervo está no formato **23** e o arquivo da pasta, no **9 nível 3**, num arquivo de nome novo terminado em `-g3` (`ponte-sync-g3.ponte`). A 0.54.1 não muda o formato. Na 0.52.0 e na 0.53.0 eram **22** e **9** (arquivo `-formato9`, que já levava a identidade de cada item, [8.9](#89-identidade-dos-itens-e-cartões-0520)); de 0.48.0 a 0.51.0, **21** e **8**. O que fazer:

1. **Atualize primeiro o computador principal**, depois os outros computadores e o celular. Com a pasta compartilhada, atualize todos os aparelhos que usam a pasta.
2. Uma versão mais antiga **recusa o acervo e o arquivo novos e não muda nada neles**: o Ponte 0.47.x e o Ponte de bolso 0.20.x dizem para atualizar (*Este acervo foi criado por uma versão mais nova do Ponte; atualize o Ponte antes de abri-lo.*, ou *O arquivo de sincronização foi gravado por uma versão mais nova do Ponte. Atualize o Ponte.*). Nada se perde: instale a versão nova e abra de novo.
3. Um computador já atualizado, ligado a um principal ainda antigo, não grava o que o principal não entende e avisa: *O computador principal está numa versão anterior do Ponte, que ainda não guarda projetos. Atualize o Ponte no computador principal e tente de novo.* (para os feriados do acervo, as categorias, as propostas da IA ou os recursos, a mesma frase com *os feriados do acervo*, *categorias*, *as propostas da IA* ou *recursos*; para o planejamento, *Atualize o Ponte no computador principal para sincronizar tarefas.*).

**Da 0.52/0.53 para a 0.54: todos precisam atualizar.** A 0.54.0 muda de novo o formato do acervo e o do arquivo da pasta, para que a Lixeira de projetos, categorias, atendimentos e reservas, e a marca dos números de registro manual já usados, cheguem a todos os aparelhos sem que uma versão anterior as apague ao regravar. Uma versão anterior (Ponte 0.53 ou anterior, Ponte de bolso 0.29 ou anterior) não sincroniza mais com quem já atualizou.

- **Antes de instalar**, sincronize cada aparelho uma última vez.
- **No computador**, ao abrir a 0.54 pela primeira vez, o Ponte passa o acervo para o formato 23 depois de guardar uma cópia conferida em `backupsntes-do-acervo-23-<data>.sqlite3`. Se não conseguir naquele momento (falta de espaço, por exemplo), o acervo abre **só para consulta**: as listas e as exportações funcionam, mas nada é gravado nem sincronizado (*O acervo está aberto só para consulta: nada pode ser gravado nem sincronizado até a atualização terminar, e nada foi perdido.*). Uma faixa no alto diz o motivo e traz **Tentar de novo**; a próxima abertura também tenta de novo.
- **Pasta compartilhada.** O primeiro computador 0.54 que sincroniza grava o acervo num arquivo novo na mesma pasta, terminado em `-g3` (`ponte-sync-g3.ponte`, ao lado de `ponte-sync.ponte` e de `ponte-sync-formato9.ponte`). Os nomes antigos viram só um aviso pequeno para as versões anteriores. **Não apague nenhum deles.**
  - Nos computadores, nada precisa ser reconfigurado: o Ponte encontra o arquivo novo sozinho.
  - Para subir a pasta, todas as pastas da lista precisam estar acessíveis, e nenhuma pode ter ao lado uma cópia feita pela nuvem ([8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)). Isso vale também para uma *Cópia de ponte-sync.ponte* feita à mão dentro da pasta: ela conta como cópia da nuvem, e a sincronização espera até ela ser apagada ou movida para fora da pasta. Até lá, o Ponte diz *Sincronize antes de atualizar o arquivo da pasta: … Enquanto isso nada foi gravado na pasta; o trabalho deste computador continua guardado aqui.*
  - **Uma pasta nova** já nasce com o arquivo `-g3`.
  - **No celular**, o Ponte de bolso 0.30 pede uma vez para escolher o arquivo novo: *O arquivo da pasta foi atualizado. Escolha em Ajustes o arquivo ponte-sync-g3.ponte, na mesma pasta do Drive.* Antes de algum computador subir a pasta, ele espera: *O arquivo da pasta ainda é da versão anterior. Sincronize primeiro um computador com o Ponte atualizado; até lá o trabalho fica guardado aqui.* O celular não cria pasta: num arquivo vazio, ele pede para criar a pasta num computador.
  - Uma versão anterior que ainda abra a pasta recusa o arquivo **antes de gravar qualquer coisa** e guarda as alterações dela. Se ela ainda conseguir gravar um nome antigo bem no momento da troca, o próximo computador atualizado guarda essa cópia à parte, aproveita as criações e transforma o resto em cartões, com o conteúdo.
- **Equipe.** Atualize primeiro o computador principal. Um principal na 0.54 recusa os computadores da versão anterior até que atualizem, e um computador na 0.54 ligado a um principal antigo espera. Nos dois casos, a fila fica guardada.

**Da 0.51 para a 0.52: todos precisam atualizar.** A 0.52.0 muda o formato do acervo e o do arquivo da pasta, e uma versão anterior não sincroniza mais com quem já atualizou.

- **Antes de instalar**, sincronize cada aparelho uma última vez.
- **No computador**, ao abrir a 0.52 pela primeira vez, o Ponte passa o acervo para o formato 22 depois de guardar uma cópia conferida em `backups\antes-do-acervo-22-<data>.sqlite3`. Se não conseguir naquele momento (falta de espaço, por exemplo), abre o acervo como estava, avisa o motivo e tenta de novo na próxima abertura.
- **Pasta compartilhada.** O primeiro computador atualizado, sem nada pendente, grava o acervo num arquivo novo na mesma pasta, com `-formato9` no nome (`ponte-sync-formato9.ponte`, ao lado de `ponte-sync.ponte`). O arquivo antigo vira só um aviso pequeno para as versões anteriores. **Não apague nenhum dos dois.**
  - Nos computadores, nada precisa ser reconfigurado.
  - No celular, o Ponte de bolso 0.28 pede uma vez para escolher o arquivo novo em **Ajustes ▸ Trocar arquivo**.
  - Com algo pendente, o Ponte segue no formato anterior e diz *Sincronize antes de atualizar o arquivo da pasta: …*. O mesmo vale enquanto houver ao lado do arquivo uma cópia criada pela nuvem ([8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)) e para um acervo que cabe no arquivo antigo mas não no novo, que leva as identidades: este continua sincronizando no formato anterior, enviando e recebendo, até caber.
  - Uma versão anterior que ainda abra a pasta recusa o arquivo **antes de gravar qualquer coisa** (*O arquivo de sincronização foi gravado por uma versão mais nova do Ponte. Atualize o Ponte.*) e guarda as alterações dela.
  - Se ela ainda conseguir gravar a pasta no formato antigo bem no momento da troca, o próximo aparelho atualizado guarda essa cópia à parte (`-divergente-`), aproveita só o que é seguro e transforma o resto em cartões, com o conteúdo: nada se perde.
- **Equipe.** Atualize primeiro o computador principal. Um principal na 0.52 recusa os computadores da versão anterior (*O computador principal foi atualizado para uma versão nova do Ponte, que exige a mesma versão nos outros computadores. Atualize o Ponte neste computador para voltar a sincronizar; as alterações continuam guardadas aqui.*). Um computador na 0.52 ligado a um principal antigo espera (*O computador principal está numa versão anterior do Ponte, que ainda não guarda a identidade dos itens. Atualize o Ponte no computador principal; as alterações continuam guardadas aqui.*). Nos dois casos, a fila fica guardada.

| Acervo / pasta | Ponte | O que entrou |
|---|---|---|
| 16 / 4 | 0.34.0 | Propostas da IA (Ponte de bolso 0.7.2) |
| 17 / 5 | 0.37.0 | Categorias |
| 19 / 6 | 0.39.0 | Planejamento das tarefas: início, fim, estimativa, tarefa pai, avisos |
| 20 / 7 | 0.47.0 | Feriados do acervo (Ponte de bolso 0.20.0) |
| 21 / 8 | 0.48.0 | Projetos (Ponte de bolso 0.21.0) |
| 22 / 9 | 0.52.0 | Identidade de cada item, a mesma em todos os aparelhos; arquivo da pasta com nome novo (`-formato9`) (Ponte de bolso 0.28.0) |
| 23 / 9 nível 3 | 0.54.0 | Lixeira de projetos, categorias, atendimentos e reservas; números de registro manual nunca dados de novo; arquivo da pasta com nome novo (`-g3`) (Ponte de bolso 0.30.0) |

A conferência da minuta (0.35.0) e as demais versões intermediárias não mudam o formato.


## 7. Atendimentos (controle do gabinete)

A área **Atendimentos** é o "livro de entrada e saída" do gabinete: cada linha é uma passagem de um documento ou de uma demanda, com entrada, responsável, situação, prazo e resultado. Substitui a planilha de controle e pode ser alimentado por ela.

### 7.1 De onde vêm os atendimentos

| Origem | Como |
|---|---|
| **Importação do SIGADOC** | Na primeira importação de cada documento, o Ponte cria o atendimento sozinho: referência = número do documento, assunto = título, entrada = hoje, responsável = você, situação *Em análise*, já ligado ao documento. Documentos juntados a outro não geram atendimento, e nova versão do mesmo documento não cria outro. A caixa **Criar atendimento ao importar do SIGADOC**, em **Ajustes ▸ Importação do SIGADOC**, desliga isso. Se o registro automático falhar (a importação em si continua valendo), a área mostra um aviso com o número do documento e o motivo, e os botões **Tentar de novo** e **Dispensar**. |
| **À mão** | Botão **Nova entrada**. |
| **Planilha** | Botão **Importar planilha** ([7.4](#74-importar-a-planilha-do-controle)). |

Se já existe um atendimento com o mesmo número e sem documento ligado (vindo da planilha, por exemplo), a importação do SIGADOC **liga** esse atendimento ao documento em vez de criar outro.

### 7.2 Ver só os de um documento

A área abre com todos os atendimentos, qualquer que seja o documento selecionado em Documentos. Para ver só os ligados a um documento, abra **Filtros** e use **Só os de ORG-OFI-2026/00042**. Enquanto a lista está restrita, uma faixa diz *Mostrando só os atendimentos de ORG-OFI-2026/00042*, com **Ver todos** para voltar a tudo. Com um documento selecionado, **Nova entrada** (ou **Ctrl+N**) cria o atendimento já ligado a ele, com o número dele como referência.

### 7.3 A ficha do atendimento

Clicar numa linha da tabela abre a ficha num painel à direita, com os botões **Salvar**, **Descartar alterações**, **Encerrar** (ou **Reabrir**), **Fechar ficha** e **Mover para a Lixeira…**. Na tabela, *Situação* e *Prazo* aparecem como etiquetas coloridas. A tabela mostra as colunas que cabem na largura: *Referência*, *Assunto*, *Situação* e *Prazo* sempre; *Responsável*, *Entrada*, *Tempo* e *Destino / Saída*, conforme o espaço. **Abrir o documento** na ficha leva ao documento ligado, com **Voltar ao atendimento** no alto.

| Seção | Campo | Opções ou exemplo |
|---|---|---|
| Identificação | Referência | `ORG-PRO-2026/01234`, ou um código provisório como `DEMANDA-17` |
| | Entrada | `03/11/2026` |
| | Responsável | `FULANA` (botão **Atribuir a mim**) |
| | Recebido de | `Gabinete do Secretário` |
| Situação e prioridade | Situação | *A distribuir*, *Em análise*, *Em elaboração*, *Aguardando deliberação*, *Aguardando resposta*, *Suspenso (Stand By)*, *Encerrado*, *Cancelado* |
| | Prioridade e motivo | *Alta* / `prazo legal de 15 dias` |
| Prazo | Prazo | `18/11/2026` |
| | Tipo de prazo | *Prazo oficial*, *Meta interna*, *Cobrança de retorno*, *Texto / a confirmar* |
| Condições e relações | Retorno para UAS? | *Não informado*, *Sim*, *Não* |
| | Assinado? | *Não informado*, *Sim*, *Não* |
| | Agendado, Documento sensível | caixas de marcar |
| | Apensado / juntado | `apensado ao ORG-PRO-2026/01200` |
| Resultado | Entrega prevista | *Despacho*, *CI*, *Ofício*, *Informação Técnica*, *Parecer*, *Nota Técnica*, *Termo* |
| | Resultado da etapa | *Em aberto*, *Encaminhado / Tramitado*, *Arquivado no controle local*, *Respondido*, *Ciência registrada* |
| | Data de saída, Enviado para | `20/11/2026` / `Procuradoria` |
| | Assunto, Observações | texto livre |

Só a **referência ou o assunto** é obrigatório.

**Ligar a um documento.** Em **Ligar a um documento do acervo**, digite parte do número, do assunto ou do texto e escolha o documento na lista (setas e Enter também servem). A referência passa a ser o número do documento e fica travada enquanto ligado; **Desligar do documento** libera. O Resumo do documento passa a mostrar o atendimento.

**Tarefas deste atendimento.** Lista as tarefas criadas a partir dele, com situação, prazo e **Abrir**. O botão **Criar tarefa** cria, na área Tarefas, uma tarefa com a prioridade, o prazo e o responsável do atendimento. Com um documento ligado, a tarefa é desse documento (sem título, chama-se *Analisar atendimento …*); sem documento ligado, ela é criada sem documento, aparece na área Tarefas como **Sem documento** e, sem título, chama-se *Dar andamento ao atendimento …*. A tarefa e o registro dela na linha do tempo são gravados juntos: ou ficam os dois, ou nenhum.

**Anexos.** Depois de salvo, o atendimento aceita arquivos seus ([5.6](#56-anexos)).

**Linha do tempo.** Cada mudança de situação ou de responsável vira um evento datado. Você também registra eventos à mão, como *"cobrado retorno por telefone"*.

**Mover para a Lixeira.** Desde a 0.54.0, **Mover para a Lixeira…**, na ficha, leva o atendimento para a **Lixeira** ([10.4](#104-lixeira)), com confirmação: *Mover o atendimento ORG-ATD-0001 para a Lixeira? Os anexos vão com ele, e os usos ligados mantêm o vínculo. As tarefas e o documento ligado permanecem.* De lá ele volta com os anexos e os vínculos. Só quando é apagado de vez os anexos são apagados e as reservas ligadas perdem o vínculo (*Atendimento ORG-ATD-0001 apagado de vez. 1 reserva perdeu o vínculo com o atendimento.*). Desfazer a importação de uma planilha continua apagando de vez os atendimentos que ela criou e não foram editados, e diz quantas reservas perderam o vínculo.

### 7.4 Importar a planilha do controle

Para quem já mantém o controle em Excel (arquivo `.xlsx`, aba `PROCESSOS`):

1. **Importar planilha** → **Escolher planilha…** → **Ler a planilha**.
2. A **prévia** lista cada linha com referência, assunto, responsável, entrada, situação, prazo, alertas e se **já está registrada** (mesma referência e mesma data de entrada). Nada é gravado ainda.
3. Clique em **Importar só as N novas** (ou em importar todas). A planilha original nunca é alterada.

Como as colunas viram campos:

| Coluna | Vira |
|---|---|
| B | Entrada (datas do Excel e textos como `22/10/26` são entendidos) |
| C | Responsável |
| D | Referência (define se a linha já existe) |
| I | Recebido de |
| J | Retorno para UAS? (`Sim`/`Não`; outro valor gera alerta) |
| K | Prazo. Texto como `PRAZO DIA 18` fica como *a confirmar*, com alerta |
| L | Observações |
| M | Verificação, que vira situação, prioridade e resultado. Ex.: `Tramitado` vira *Encaminhado*; com retorno da UAS fica *Aguardando resposta*; `Urgente` vira prioridade urgente |
| N | Assinado? (vazio = *não informado*, nunca "não") |
| O, P, Q, R | Saída, Entrega prevista, Enviado para, Assunto |

Linhas só com fórmulas são ignoradas. A mesma referência com datas de entrada diferentes vira **duas passagens**. Cada atendimento guarda a **linha original da planilha**, visível na ficha. Uma importação pode ser desfeita em **Importações anteriores ▸ Desfazer importação…**: o Ponte pede confirmação e preserva o que você já editou, ligou a tarefa ou anexou.

### 7.5 Filas e filtros

- **Fila:** a lista suspensa no alto da área (por exemplo *Fila: Minhas pendências (3)*) mostra quantos atendimentos há em cada fila: *Minhas pendências*, *Sem responsável*, *Prazo vencido*, *Vence hoje*, *Vence nos próximos dias* (ajuste os dias), *Aguardando resposta*, *Retorno para UAS*, *Aguardando assinatura*, *Sem atualização no período*, *Com alerta de revisão*. **Cobranças de hoje (N)**, na mesma lista, reúne o que precisa ser cobrado hoje: a próxima cobrança marcada que chegou, um prazo do tipo *Cobrança de retorno* sem contato desde então, ou *Aguardando resposta* sem retorno há N dias. Cada cartão traz **Registrar cobrança…** (o contato, como *Cobrado por telefone*, com a opção de já marcar a próxima: **Amanhã**, **Em 3 dias**, **Em 1 semana** ou uma data) e **Próxima cobrança em…**. O **prazo oficial não muda**: a cobrança e a próxima data ficam na linha do tempo do atendimento. No celular, o mesmo aparece em **Atendimentos ▸ Cobranças de hoje**.
- **Filtros** abre responsável, origem, destino e situação, e **Só os de <número>** ([7.2](#72-ver-só-os-de-um-documento)).
- Clique no título de uma coluna para ordenar. A coluna *Tempo* mostra os dias desde a entrada e os dias aguardando retorno externo.

---

## 8. Mais de um computador: equipe e pasta compartilhada

Em **Ajustes ▸ Equipe e sincronização** você escolhe um de quatro modos. Trocar de modo nunca apaga dados.

No alto da página, um resumo diz como este computador está trabalhando, mostra uma etiqueta de situação (por exemplo *Em dia*, *Sem conexão*, *Pasta fora de alcance*), a última sincronização e, nos modos que sincronizam, o botão **Sincronizar agora**. Os quatro modos aparecem como cartões compactos, em **Como este computador trabalha**:

| Modo (cartão) | Para quem | Como os computadores se falam |
|---|---|---|
| **Só neste computador** | uma pessoa, um computador (padrão) | não se falam |
| **Computador principal** | a máquina que centraliza a equipe | os colegas se conectam a ela pela rede interna |
| **Conectar ao computador principal** | os demais colegas | pela rede interna, com um código de conexão |
| **Pasta compartilhada** | uma pessoa em casa e no trabalho, sem rede entre os dois | por um arquivo cifrado numa pasta do Google Drive, OneDrive ou pendrive |

Os botões principais de cada modo ficam logo depois dos campos, com a etiqueta **Não salvo** enquanto houver alterações sem salvar.

Um aviso que vale para todos: **não instale o Ponte nem copie o acervo para dentro do Google Drive ou do OneDrive.** O acervo é cifrado pela sua conta do Windows e só abre na máquina que o gravou; além disso, um banco de dados dentro de pasta sincronizada se corrompe. Os modos abaixo são a forma segura. Para levar o acervo a outro computador sem montar uma equipe, há também a **cópia portátil**, com senha ([10.3](#103-backup)).

### 8.1 Equipe na rede interna

Um computador do gabinete é o **principal**; os outros se conectam a ele. Nada vai para a internet. Cada computador guarda sua cópia completa e protegida do acervo.

**No computador principal:**

1. *Seu nome na equipe*: `BELTRANO`.
2. Escolha o cartão **Computador principal** e clique em **Salvar e ficar disponível agora**.
3. Clique em **Copiar código de conexão** e envie o texto aos colegas. É algo assim:
   ```
   Código de conexão do Ponte (gabinete):
   ponte://conectar?host=http%3A%2F%2F192.168.1.10%3A7878&chave=ponte-3f9c…
   ```
4. Marque **Ficar disponível para a equipe sempre que o Ponte abrir**, para não repetir o passo 2.

**Nos outros computadores:**

1. *Seu nome na equipe*: `FULANA`.
2. Escolha o cartão **Conectar ao computador principal**, cole o código em *Código de conexão* e clique em **Usar código**. O Ponte testa a conexão na hora. **Testar conexão** repete o teste, e o resultado aparece logo abaixo do botão.
3. Clique em **Salvar e sincronizar acervo agora**. A partir daí vale neste computador o acervo do gabinete. Se ele já tem qualquer item (documentos, tarefas, projetos, recursos, categorias, modelos, feriados salvos ou itens na Lixeira), o Ponte pergunta antes de substituir o conteúdo local pelo do computador principal e guarda uma cópia conferida do acervo daqui; enquanto você não confirma, nada é enviado.

Pronto: importações, notas, minutas, tarefas e atendimentos de todos vão para o mesmo acervo, com o nome de quem fez cada coisa.

**Se o principal desligar**, nada para. Cada computador continua salvando localmente (a mensagem avisa *Salvo neste computador… será enviado ao reconectar*) e envia tudo quando a conexão volta, na ordem em que foi feito. O que foi criado sem conexão (uma tarefa, um atendimento, um anexo) pode receber outro número no principal; o Ponte acompanha essa troca, e as alterações seguintes chegam ao item certo. Se o principal quebrar de vez, qualquer colega pode marcar o próprio computador como principal e distribuir um novo código: o acervo dele já está completo.

**Se os colegas não conseguirem conectar**, peça à TI para liberar a porta **7878 (TCP)** no Firewall do Windows do computador principal. No modo principal, a página traz um aviso com a porta em uso e, ao passar o mouse sobre ele, o comando pronto.

### 8.2 Uma pessoa, dois computadores: pasta compartilhada

Os computadores trocam o acervo por um arquivo chamado `ponte-sync.ponte`, cifrado com uma senha sua, guardado nas pastas que você indicar. Desde a 0.54.0, o acervo fica num arquivo ao lado dele, terminado em `-g3` (`ponte-sync-g3.ponte`; na 0.52 e na 0.53 era `ponte-sync-formato9.ponte`), e os nomes antigos guardam só o aviso para as versões anteriores. Você continua apontando para `ponte-sync.ponte` nos computadores, e o Ponte encontra o arquivo certo sozinho ([6.11](#611-atualizar-entre-versões-formato-do-acervo)). Não apague nenhum deles. Depois de uma troca de senha (abaixo), o número do fim muda (`-g4`, `-g5`…).

Cada computador guarda também, ao lado do próprio acervo, a última cópia que gravou (`acervo.sqlite3-guarda.ponte`, cifrada com a mesma senha). Se outro participante gravar o arquivo da pasta a partir de uma versão antiga (um celular cujo app do Drive ainda não recebeu a versão nova, dois computadores gravando ao mesmo tempo), o que este computador tinha gravado volta na sincronização seguinte. Quando a pasta só está atrasada (a nuvem ainda não entregou a última gravação), o Ponte continua esperando, como antes.

**No primeiro computador:**

1. Escolha o cartão **Pasta compartilhada**. Se uma pasta estiver fora de alcance, a página diz o que fazer (por exemplo, abrir o Google Drive e esperar a pasta aparecer).
2. **Adicionar pasta…** e escolha uma pasta do Google Drive, do OneDrive, de um pendrive ou da rede. Pode adicionar mais de uma.
3. Crie a **senha de sincronização** (mínimo de 8 caracteres) e repita. Anote-a em lugar seguro: sem ela, o arquivo não abre em lugar nenhum, nem para os autores do Ponte.
4. **Salvar e sincronizar agora**. O arquivo é criado a partir do seu acervo.

**No segundo computador:** instale o Ponte, escolha o mesmo modo, aponte para a mesma pasta e informe a mesma senha. Se ele já tiver qualquer item (documentos, tarefas, projetos, recursos, categorias, modelos, feriados salvos ou itens na Lixeira), o Ponte pergunta antes de substituí-lo pelo conteúdo da pasta e guarda uma cópia conferida do acervo daqui; enquanto você não confirma, nada é enviado.

Como funciona no dia a dia:

- **Quando sincroniza:** ao abrir o Ponte, a cada 5 minutos, em **Salvar e sincronizar agora** ou no botão **Sincronizar** da barra inferior. Ao fechar com alterações ainda não enviadas, o Ponte avisa.
- **Espere a nuvem terminar** de sincronizar a pasta antes de abrir o Ponte no outro computador.
- **Só o que mudou** entra. PDFs e anexos só são copiados quando faltam.
- **Várias pastas:** o Ponte usa a cópia mais recente e grava em todas as que alcançar. Se duas pastas divergirem, as alterações de uma e de outra são conciliadas.
- **A senha** fica guardada no acervo de cada computador, cifrada pela conta do Windows. Desmarque **Guardar a senha neste computador** para digitá-la a cada sessão.
- **Proteção do arquivo:** chave derivada da senha por PBKDF2 e cifra AES-256-GCM.
- **Trocar a senha da pasta** (0.54.0): em **Ajustes ▸ Equipe e sincronização ▸ Trocar a senha da pasta**, com todas as pastas da lista conectadas. A senha nova precisa ser uma que esta pasta nunca usou. Depois, digite-a em cada aparelho; o celular pede a senha nova e o arquivo novo da pasta. Trocar a senha impede que um aparelho com a senha antiga leia o que for gravado daqui em diante, mas não tira dele o acesso à pasta no Drive: para isso, retire o compartilhamento da pasta ([`GUIA_DO_USUARIO.md`](GUIA_DO_USUARIO.md), seção 9).

### 8.3 Conflitos de edição

Um conflito acontece só quando o **mesmo item** foi alterado nos dois lados enquanto estavam sem contato. O cartão *Edições em conflito*, em Ajustes ▸ Equipe e sincronização, mostra, campo a campo, o valor de cada lado e **quem alterou** (*só por você*, *só no computador principal*, *pelos dois lados*), e oferece:

- **Combinar as duas versões…** — cada campo fica com o lado que o alterou; textos alterados dos dois lados são juntados; nos demais campos alterados dos dois lados, a sua versão prevalece e o valor do outro lado fica anotado no próprio item. Nada se perde em silêncio.
- **Usar só a minha versão…**
- **Usar só a do computador principal…**

Todas pedem confirmação.

**Alteração sua recusada ao juntar as cópias da pasta.** Se, ao juntar as cópias das pastas, uma alteração sua for recusada (o item mudou em outro computador depois da versão sobre a qual você a fez), ela chega a você como um **cartão de conflito** na sincronização seguinte, e não some. Um cartão que você já resolveu não volta de uma cópia antiga da pasta.

**O cartão guarda a alteração como ela foi feita (0.52.0).** **Usar só a minha versão…** e **Combinar as duas versões…** reaplicam essa alteração original no item em que ela foi feita, reconhecido pela identidade, e nunca pelo número ([8.9](#89-identidade-dos-itens-e-cartões-0520)). Se o item não existe mais, essas opções não aparecem: restam **Copiar o texto** e **Dispensar o aviso**.

Um caso especial: se o computador principal recusou a criação de um item feito sem conexão (por exemplo, a tarefa de um documento que um colega mandou para a lixeira), as alterações seguintes desse item não têm onde cair. Elas aparecem como aviso (no cartão *Alterações a enviar*, da mesma seção), sem as opções acima, só com **Dispensar o aviso**: refaça a alteração à mão, se ainda for necessária.

### 8.4 O indicador na barra inferior

| Texto | Significado |
|---|---|
| `● só neste computador` | sem rede configurada |
| `● computador principal ativo` | este computador está atendendo a equipe |
| `● conectado • atualizado há 3 min` | conectado ao principal |
| `● sem conexão com o principal • 2 a enviar` | trabalhando sem o principal; duas alterações esperam |
| `● em dia há 3 min` | pasta compartilhada sincronizada |
| `● 2 a enviar` | pasta compartilhada com alterações a enviar |
| `● pasta fora de alcance` | a pasta não está acessível agora |
| *"Atualize o Ponte no computador principal para sincronizar tarefas."* | Este computador (ou o celular) já está numa versão que o principal ainda não conhece (aqui, a 0.39 contra a 0.38). Atualize primeiro o principal ([6.11](#611-atualizar-entre-versões-formato-do-acervo)). Nada se perdeu. |
| `Computador principal (…) • aguardando sua confirmação (ver Ajustes ▸ Equipe e sincronização)` (ou, na pasta compartilhada, `Pasta compartilhada • aguardando sua confirmação…`) | A sincronização parou numa pergunta: nada foi enviado nem substituído ([8.5](#85-quando-a-sincronização-pede-confirmação-ou-deixa-algo-de-lado)). |
| `gravado em 1 pasta • ⚠ 1 pasta não regravada (revisão N)` | Uma das pastas não pôde ser regravada ([8.5](#85-quando-a-sincronização-pede-confirmação-ou-deixa-algo-de-lado)). |
| `● ⚠ 2 conflito(s) de edição` | há conflitos a decidir |

Passe o mouse para a frase completa e clique para abrir Ajustes ▸ Equipe e sincronização. Durante uma sincronização, a mesma linha mostra a etapa em andamento.

### 8.5 Quando a sincronização pede confirmação ou deixa algo de lado

Desde a 0.48.1, a sincronização prefere parar e perguntar a decidir sozinha quando poderia perder alterações. Três situações, e mais a primeira entrada:

**A primeira entrada numa pasta ou num computador principal (0.54.0).** A pergunta diz o que vai entrar, por exemplo *Pasta “Drive”, revisão 41, 1.203 documentos, gravada em 27/11/2026 18:02*, e o "sim" vale só para essa cópia. Se a cópia da pasta mudar entre a pergunta e o "sim", nada é substituído e o Ponte pergunta de novo: *A cópia da pasta mudou desde a pergunta (era a revisão 41, agora é a 44). Confirme de novo para continuar.* Com um computador principal, a primeira entrada tem dois passos: o primeiro "sim" só deixa o Ponte consultar o principal, sem enviar nada; a segunda pergunta diz a revisão e quantos documentos entram, e só o segundo "sim" substitui. Os registros, as tarefas e os anexos criados aqui que esperavam envio entram na pasta junto com o que se fez neles; as outras alterações que esperavam envio ficam em **Edições em conflito**, com o texto. O mesmo vale no celular, na pergunta **Entrar na pasta**.

**O computador principal "voltou no tempo".** Se o principal foi restaurado de uma cópia de segurança, o acervo dele pode estar atrás do que este computador já recebeu, ou ser outro, com história diferente. Para não enviar alterações a um acervo que não é mais aquele, este computador não envia nem substitui nada e mostra, em **Ajustes ▸ Equipe e sincronização**, um aviso que começa por uma destas frases:

- *O computador principal voltou a uma cópia mais antiga do acervo (revisão N; este computador já tinha recebido a M)*
- *O acervo do computador principal foi trocado por outro (uma cópia de segurança restaurada, por exemplo), com uma história diferente da que este computador recebeu*

e continua: *Nada foi enviado nem substituído aqui: as alterações deste computador continuam guardadas. Se você confirmar, uma cópia do acervo daqui é guardada primeiro na pasta … \copias-antes-da-substituicao; depois o acervo daqui passa a ser o do computador principal e as alterações que esperavam envio ficam em Conflitos de edição, para você refazer ou descartar.* A barra inferior diz *aguardando sua confirmação*. O que fazer:

1. Confira com quem cuida do computador principal se a volta foi intencional.
2. Se foi, clique em **Substituir o acervo deste computador e sincronizar**. Antes de trocar, o Ponte guarda uma cópia verificada do acervo daqui na pasta `copias-antes-da-substituicao`, ao lado do arquivo do acervo (`%LOCALAPPDATA%\PonteProj`, salvo outra pasta de dados); se a cópia não puder ser feita, nada é substituído. Repetir a operação com o acervo igual reaproveita a mesma cópia. Cada alteração que esperava envio aparece em **Edições em conflito**, com o texto *O computador principal voltou a uma história anterior; esta alteração não foi enviada. Uma cópia do acervo anterior a esta substituição ficou em …* e só a opção **Dispensar o aviso**: refaça à mão o que ainda valer.
3. Se não tem certeza, clique em **Cancelar**: nada muda, as alterações continuam guardadas aqui, e a pergunta volta na próxima sincronização enquanto o principal estiver assim.

Quando não precisar mais dessas cópias, pode apagar a pasta.

**Pasta compartilhada: uma cópia "divergente".** Se, ao sincronizar, a cópia que está numa pasta tinha alterações que não puderam ser reaplicadas (por exemplo, dois aparelhos gravaram sem se ver), o Ponte primeiro guarda essa cópia ao lado, com o nome do arquivo seguido de `-divergente-` e um código (`ponte-sync-divergente-a1b2c3d4e5f60789.ponte`), e só então a regrava. O aviso diz: *A cópia de … tinha alterações que não puderam ser reaplicadas; ela foi guardada em …*. O arquivo `-divergente-` é uma cópia de segurança comum (cifrada com a mesma senha): o Ponte não o usa nas sincronizações seguintes e não o apaga sozinho (depois de 90 dias, oferece apagá-lo, com a sua confirmação: [8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)). Guarde-o até conferir que nada faltou no acervo; depois pode apagá-lo.

**Uma pasta que não foi regravada.** Quando uma pasta não pôde ser gravada (sem espaço, somente leitura, Drive travado) ou a cópia de segurança dela não pôde ser feita, o resumo da sincronização traz *⚠ N pasta(s) não regravada(s)* (por exemplo, `gravado em 1 pasta • ⚠ 1 pasta não regravada (revisão 42)`) e uma nota *… não foi regravada, para não perder o que só ela tem: <motivo>*. Nada se perde: a pasta fica como estava e as alterações continuam neste computador. Resolva o motivo mostrado e sincronize de novo.

No Ponte de bolso, as mesmas proteções valem para o arquivo do Drive; o celular só adota um arquivo novo quando não tem alterações a enviar, e conserva a cópia pendente (`pendente.ponte`) até o Ponte confirmar que ela foi reunida ou guardada ([`mobile/README.md`](mobile/README.md)).

### 8.6 Registro manual que muda de número ao sincronizar

Um registro manual criado sem acesso à cópia compartilhada (sem o computador principal, ou sem a pasta) pode receber outro número ao sincronizar, porque a cópia já tinha um registro com aquele número. Vale para a pasta compartilhada e para a equipe.

- **Enquanto não foi enviado**, o número vem marcado como **Número provisório**: ele pode mudar ao sincronizar.
- **O aviso.** Quando o número muda, a tela Hoje mostra o cartão **Registro com número alterado**, com o botão **Abrir o registro**; ele fica até você tocar em **Entendi**. O resumo da sincronização repete a frase: *O registro “…” passou de … para … ao sincronizar.*
- **O número antigo não se perde.** Ele continua na busca deste computador e aparece na ficha como **Número anterior neste computador**.
- **As edições acompanham o registro.** O que foi alterado nesse intervalo vai para o número novo. Se o Ponte não consegue confirmar a qual registro uma edição pertence, ele não a aplica: ela vira um aviso em **Edições em conflito**, que guarda o texto, com o botão **Copiar o texto**.
- **Com o formulário do registro aberto**, se a sincronização mudar o registro por baixo, **Salvar** grava no registro certo e avisa quando o número mudou. Se o Ponte não consegue confirmar que é o mesmo registro, não grava e mantém o texto na janela: copie-o, reabra o registro e cole.

**Número reaproveitado (resolvido na 0.52.0).** Desde a 0.52.0, a edição de um registro manual leva a identidade do registro, e não só o número. Se o registro foi apagado de vez e o número dele foi dado a um registro novo enquanto a edição estava a caminho, ela não é gravada no registro novo. Ela vira um aviso: *O registro desta edição não está mais disponível (foi excluído, está na Lixeira ou não pôde ser reconhecido com certeza). A edição não foi gravada em nenhum registro.* ([8.9](#89-identidade-dos-itens-e-cartões-0520)).

**Limite conhecido.** Um aviso antigo pode perder o botão **Abrir o registro** se todas as versões que identificavam o registro forem apagadas de vez.

### 8.7 Tamanho do arquivo, cópias criadas pela nuvem e o que não sincroniza

Três avisos do modo pasta compartilhada, que aparecem em **Ajustes ▸ Equipe e sincronização**, junto das pastas. O Ponte só olha e avisa: nada disso muda o seu acervo.

**O tamanho do arquivo da pasta.** O arquivo da pasta (`ponte-sync.ponte`; desde a 0.54.0, `ponte-sync-g3.ponte`, onde fica o acervo; na 0.52 e na 0.53, `ponte-sync-formato9.ponte`) pode ter até **512 MB**. Abaixo de cada pasta o Ponte mostra o tamanho atual e quanto ainda cabe, por exemplo: *Tamanho do arquivo: 120 MB de 512 MB (23%). Cabem mais 392 MB.*

- **A partir de 70%**, aparece um aviso: *O arquivo da pasta está com 359 MB de 512 MB (70%). Perto do limite, o que for acrescentado pode não caber.* Ao chegar ao limite, a frase passa a dizer *Ele chegou ao limite: o que for acrescentado talvez não caiba.* Os dois avisos terminam com o conselho: *Para liberar espaço, esvazie a Lixeira (Ajustes ▸ Lixeira) e remova os anexos grandes que não precisam ir para os outros aparelhos.*
- **Se o acervo passa de 512 MB**, o Ponte recusa a gravação **antes de gravar qualquer coisa** e diz: *O acervo passa de 512 MB e não cabe no arquivo de sincronização (daria 600 MB). Nada foi gravado.*, com o mesmo conselho. A pasta continua como estava e o acervo deste computador não é tocado. Esvazie a Lixeira ou remova anexos grandes e sincronize de novo.
- **Na passagem para o arquivo novo (0.52.0)**, um acervo que ainda cabe no arquivo antigo, mas não no novo (que leva a identidade de cada item), não para de sincronizar: continua no formato anterior, enviando e recebendo, e a mensagem da sincronização diz *Sincronize antes de atualizar o arquivo da pasta: o acervo não cabe no arquivo novo da pasta (daria …; o limite é 512 MB). Para liberar espaço, esvazie a Lixeira (Ajustes ▸ Lixeira) e remova os anexos grandes que não precisam ir para os outros aparelhos. Até lá o Ponte continua sincronizando no formato anterior.* Com espaço, a passagem acontece numa sincronização seguinte.
- **No celular**, **Ajustes ▸ Sincronização** mostra a mesma linha de tamanho e o aviso (*O arquivo do Drive está com …*). O celular não tem Lixeira nem tela de anexos: para liberar espaço, use o Ponte do computador.

**Cópias criadas pela nuvem.** Quando dois aparelhos gravam o arquivo ao mesmo tempo, o Google Drive ou o OneDrive pode guardar a gravação de um deles como um arquivo ao lado, com nomes como `ponte-sync (1).ponte`, `ponte-sync (cópia em conflito de …).ponte`, `Cópia de ponte-sync.ponte` ou `ponte-sync-NOME-DO-COMPUTADOR.ponte`. O Ponte procura esses arquivos nas pastas configuradas (no máximo uma vez por minuto) e, se achar, avisa: *Há um arquivo ao lado de ponte-sync.ponte que parece uma cópia feita pela nuvem quando dois aparelhos gravaram ao mesmo tempo: …*

- **O Ponte não usa nem junta essas cópias.** Elas podem ter alterações de outro aparelho que não chegaram ao acervo.
- **Não apague agora.** Sincronize também nos outros aparelhos (cada um recupera o que gravou), confira se nada faltou no acervo e só então apague a cópia, você mesmo.
- **Cópias `-divergente-` antigas.** As cópias que o Ponte mesmo guardou ([8.5](#85-quando-a-sincronização-pede-confirmação-ou-deixa-algo-de-lado)) com mais de **90 dias** ganham, quando o Ponte confere que são dele (mesmo acervo, fora de uso neste computador e com o conteúdo batendo com o código do nome), o botão **Apagar estas cópias antigas…**. Ele mostra o nome, o tamanho e a idade de cada uma e pede confirmação (**Apagar** ou **Cancelar**). Elas não vão para a Lixeira do Windows e não voltam. Um arquivo que mudou antes de ser apagado é mantido.
- **O que o Ponte não reconhece.** Um arquivo com nome de cópia `-divergente-` e mais de 90 dias que o Ponte não consegue confirmar como cópia dele aparece numa lista, com o motivo (*… que o Ponte não reconhece como cópia que ele mesmo guardou*). Para esses, o Ponte **não oferece apagar**: se quiser tirá-los, confira o que são e apague você mesmo.
- **O celular não vê essas cópias**: ele só tem permissão para o arquivo que você escolheu, não para a pasta. Quem avisa de cópias criadas pela nuvem é o Ponte do computador.

**O que não sincroniza.** Cada aparelho guarda sozinho algumas coisas, que não vão para os outros. Uma linha em letra pequena, nos modos pasta compartilhada e conectado ao principal, lembra quais:

- **No computador:** *a chave e as configurações da IA, as contas de e-mail, os lembretes e avisos deste aparelho, as conferências de minuta, a permissão de enviar documentos à IA, o prazo de guarda da Lixeira, a aparência e os filtros guardados.*
- **No celular** (Ajustes ▸ Sincronização): *as contas de e-mail, os avisos de prazos e os lembretes deste aparelho, a ligação com a agenda do celular, o bloqueio do aplicativo, o seu nome nas tarefas e os filtros guardados.*

Configure essas coisas em cada aparelho que for usá-las.

### 8.8 Quando a sincronização guarda uma cópia à parte, ou para

Nada some em silêncio. O que a pessoa vê:

- **Um item que só uma das cópias tinha.** Se a sincronização fizesse desaparecer um item que apenas uma das cópias guardava, o Ponte guarda antes uma **cópia conferida** à parte e diz quais são os itens e onde está a cópia: *A cópia de segurança deste computador tinha … que não estão no resultado desta sincronização: …. Ela foi guardada em …; nada foi reinserido no acervo.* (para uma pasta: *A cópia de … tinha … Ela foi guardada em … antes de ser regravada…*; para o acervo daqui: *Uma cópia do acervo daqui, de antes da sincronização, foi guardada em …*). Nada é reinserido sozinho: confira, e só então apague a cópia.
- **A sincronização para quando a cópia de segurança não pode ser guardada.** Sem espaço, a mensagem diz a causa e o que fazer, por exemplo *Falta espaço no disco: libere espaço e sincronize de novo.*; em outros casos, pede para conferir as permissões da pasta. *Nada foi gravado nem substituído; a próxima sincronização tenta de novo.*
- **Versão e análise de um documento.** A versão e a análise mostradas são as capturadas ou feitas por último, e não as que chegaram por último à sincronização.
- **Descrição de anexo alterada sem conexão.** Se outro computador mudou a descrição depois, a sua alteração não sobrescreve a mudança mais nova: vira um cartão de conflito (*Este item foi alterado em outro computador depois da versão sobre a qual esta alteração foi feita; ela não foi aplicada para não desfazer a outra. Confira o item e refaça a alteração, se ainda for o caso.*). **Limite conhecido:** ligar e desligar o vínculo de um anexo continua como antes, sem esse cartão.
- **No celular**, as cópias pendentes a mais são lidas de novo na sincronização seguinte, e cada uma só é apagada quando o conteúdo dela está seguro. O que foi guardado à parte aparece na mensagem da sincronização, sob *Atenção (nada foi apagado):* ([`mobile/README.md`](mobile/README.md)).
- **`--import-plan` retomado.** Ao retomar um plano interrompido ([13](#13-para-desenvolvedores)), o Ponte confere o registro antes: se o identificador do pedido, o recibo guardado ou uma tarefa apontarem para outro documento, **nada é gravado** e a mensagem diz o que conferir.

### 8.9 Identidade dos itens e cartões (0.52.0)

Até a 0.51, cada aparelho reconhecia um item pelo número interno que ele mesmo dava, e esse número podia ser outro em outro aparelho. Desde a 0.52.0, **cada registro tem uma identidade própria, a mesma em todos os aparelhos**.

- **A edição vai sempre para o próprio item.** Uma alteração em registro, versão, nota, minuta, análise ou vínculo leva a identidade do item em que foi feita. Ela é aplicada nele em qualquer aparelho, mesmo que lá o número interno seja outro. A versão, a nota e a análise atuais de um documento são as mesmas em todos os aparelhos.
- **Tarefas, anexos, PDFs e atendimentos: desde a 0.53.0.** Na 0.52.0, uma alteração neles ainda era reconhecida pelo número interno; desde a 0.53.0 eles também são reconhecidos pela identidade. Projetos, categorias, recursos e usos sempre foram reconhecidos pelo próprio código.
- **Item não confirmado vira cartão, nunca gravação no item errado.** Se o Ponte não consegue confirmar a que registro, versão, nota, minuta, análise ou vínculo uma alteração pertence, ela não é aplicada. Vai para **Edições em conflito**, com o texto: *A alteração se refere a um item que não pôde ser reconhecido aqui com certeza (ele foi apagado, ou a alteração foi feita sobre um estado que mudou depois). Ela não foi aplicada; confira o item e refaça a alteração, se ainda for o caso.* Uma alteração cujas informações não conferem também vira cartão (*A alteração chegou danificada…*).
- **Cópias com histórias separadas.** Pode acontecer de a pasta ser atualizada por dois computadores que não se viam, ou de o computador principal ser restaurado de uma cópia antiga. Nesses casos, o aparelho que fica com a outra história **renova os códigos dos seus itens**. As edições que ele ainda tinha a enviar, sobre itens que já existiam, viram cartões com o texto. O Ponte nunca casa dois itens só porque têm o mesmo número.
- **`--import-plan` retomado pela identidade.** Uma importação de plano interrompida é retomada pela identidade do registro, e nunca pelo identificador do pedido nem pelo número, que dois aparelhos podem ter iguais. Se os códigos foram renovados depois da interrupção e o registro não pode ser reconhecido com certeza, nada é gravado ([13](#13-para-desenvolvedores)).
- **No celular**, uma foto para um registro apagado em outro aparelho fica guardada no aparelho, com **Criar registro com esta foto**, **Anexar a outro registro…** e **Descartar** ([`mobile/README.md`](mobile/README.md)).
- **Edição antiga sem prova (0.54.0).** Uma edição de registro manual que esperava envio desde antes da 0.54 e que o Ponte não consegue ligar com certeza ao registro não é mais aplicada pelo número: vira cartão em **Edições em conflito**, com **Copiar o texto**, mesmo quando teria acertado.
- **Número de registro manual nunca dado de novo (0.54.0).** O registro manual criado sem conexão fica, quando possível, com o número que recebeu no aparelho em que foi criado, e um número já usado (mesmo de um registro apagado de vez) não é dado a outro registro.

### 8.10 Alterações recentes (0.54.0)

Em **Ajustes ▸ Equipe e sincronização**, o cartão **Alterações recentes** lista o que chegou de outros aparelhos nas últimas sincronizações: o item, o que aconteceu (novo, alterado, movido para a Lixeira, apagado de vez), por quem e quando, com **Abrir** quando o item existe e **Ver todas** para a lista inteira. O resumo da sincronização diz, por exemplo, *12 alterações chegaram de outros aparelhos*. Um item que saiu sem prova de quem o apagou aparece sem autor (*não está mais no acervo*). Se o acervo da pasta foi substituído por outro, a lista recomeça com uma linha só. No celular, a mesma lista fica em **Ajustes ▸ Sincronização**. A lista não diz de que aparelho veio cada alteração.

---

## 9. IA opcional

O Ponte funciona inteiro sem IA. Ela serve para duas coisas:

- **Resumo ▸ Análise ▸ Analisar…** (depois, **Analisar de novo**): resume o documento, sugere prioridade e **propõe tarefas, um atendimento e reservas já preenchidos**, cada dado com o trecho que o sustenta. O programa confere os trechos, palavra por palavra, e procura neles as datas, as horas e as quantidades, com regras rígidas; nada é criado antes do seu **Salvar** em cada formulário ([seção 9.4](#94-propostas-conferidas-fila-e-envio)).
- **Notas e minutas ▸ Gerar com IA, Completar e Revisar:** escrevem uma minuta do tipo escolhido, completam o texto que está no editor ou o revisam. O campo **Pedido desta minuta** recebe o que você quer, como *"solicitar a informação que falta, com tom objetivo"*; com um **Modelo de trabalho** escolhido, a IA segue também as instruções dele ([seção 9.5](#95-modelos-de-trabalho)). A sugestão abre para revisão (**Levar ao editor**, **Copiar sugestão**, **Descartar sugestão**) e só vira versão quando você salvar.

Ao lado de cada botão, uma linha diz para onde os dados vão.

### 9.1 Onde a IA roda

Em **Ajustes ▸ Inteligência artificial**, escolha uma das quatro opções, apresentadas como cartões. Cada cartão diz se os textos saem do computador: *Nada sai deste computador*, *Envia os textos à Ollama*, *Envia os textos ao servidor informado* ou *Envia os textos à OpenAI*.

| Opção | Os dados saem do computador? | Custo | O que informar |
|---|---|---|---|
| **Ollama neste computador** (padrão) | **Não** | nenhum | instale o [Ollama](https://ollama.com) e baixe um modelo: `ollama pull qwen3:4b-instruct` |
| **Ollama Cloud** | Sim, para os servidores da Ollama | conta em ollama.com, gratuita por uso ou plano mensal | a chave de API criada em [ollama.com/settings/keys](https://ollama.com/settings/keys) |
| **Outro servidor** | Sim, para esse servidor | o do servidor | endereço e chave opcional. Serve para um servidor do órgão compatível com a API do Ollama |
| **ChatGPT (assinatura)** | Sim, para a OpenAI, nos EUA | usa a cota do seu plano Plus ou Pro | clique em **Entrar com o ChatGPT…** e autorize no navegador |

Em qualquer opção, clique em **Listar modelos do servidor** e escolha o modelo na lista. Depois, **Salvar** (ou saia da seção: ela é salva ao sair). Na mesma página, o card **Testar a IA com casos fictícios** confere como a IA escolhida se sai ([seção 9.4](#94-propostas-conferidas-fila-e-envio)).

**Sigilo e LGPD.** Nas opções em que os dados saem do computador, o envio acontece a cada clique em Analisar ou Gerar, e nunca ao importar. **Sai:** o texto do documento, com número, título, tipo, datas e, quando existem, remetente, destinatário e interessado; as notas e o contexto de trabalho salvos; o texto das fontes selecionadas, identificadas só como *Fonte 1, página 2*; na minuta, também o pedido, as instruções do modelo de trabalho e os exemplos aprovados. Na segunda etapa da análise vão só os fatos achados na primeira, não o texto inteiro. **Não sai:** endereços da internet e números de controle internos, nomes de arquivos, os outros destinatários e as cópias de um e-mail, quem assinou ou tramitou o documento, o cadastro de recursos, as tarefas, os atendimentos e os nomes das pessoas da equipe; o casamento de uma reserva proposta com o seu cadastro acontece neste computador. **Confirmação:** antes do primeiro envio de cada documento a um destino externo, o Ponte mostra o que sai, para onde e com qual modelo, e pede a sua confirmação, uma vez por documento e destino; ela vale também para os outros documentos cujas páginas foram escolhidas como fontes e volta a ser pedida depois que o acervo é substituído por uma sincronização com o computador principal. Com **Ollama neste computador**, nada sai e nada é perguntado, **exceto** se o modelo escolhido for de nuvem (nome terminado em *-cloud* ou *:cloud*): o texto vai então a ollama.com, e o Ponte o trata como envio externo, pergunta e diz isso. Use as opções em nuvem só com documentos que podem sair do órgão.

A configuração fica no acervo, cifrada pela sua conta do Windows. Desmarque **Guardar a chave neste computador** para manter a chave, ou a sessão do ChatGPT, só até fechar o Ponte.

### 9.2 Ollama neste computador, na prática

1. Instale o Ollama (<https://ollama.com/download>) e deixe-o aberto.
2. No Prompt de Comando, baixe um modelo: `ollama pull qwen3:4b-instruct` (cerca de 2,5 GB).
3. No Ponte, **Ajustes ▸ Inteligência artificial ▸ Ollama neste computador ▸ Listar modelos do servidor**, escolha o modelo e salve.

Se o Ollama deste computador não responder, a página mostra esses mesmos passos (instalar, abrir, baixar um modelo) e o botão **Tentar de novo**.

**Documentos longos.** O Ollama atende, por padrão, com uma janela de 4.096 tokens (de 12 a 16 mil caracteres, somando documento, notas, fontes e a resposta). Quando o pedido passa disso, o Ponte pede sozinho uma janela maior, de 8, 16 ou 32 mil tokens, a menor que serve, e a barra inferior avisa *"Documento longo: pedindo ao modelo uma janela maior"*. Janelas maiores usam mais memória, e a primeira análise longa leva alguns segundos a mais porque o Ollama recarrega o modelo. Se nem 32 mil tokens bastarem, o Ponte explica e sugere analisar sem as fontes extras ou usar outro provedor.

### 9.3 ChatGPT (assinatura), em detalhe

É o programa oficial "Sign in with ChatGPT" da OpenAI para aplicativos de código aberto que rodam no computador da pessoa.

- **Login:** o botão abre o navegador em `auth.openai.com` e volta ao Ponte por uma porta local deste computador. O Ponte não vê a sua senha e não recebe acesso às suas conversas, à memória nem à cobrança do ChatGPT.
- **Plano:** exige ChatGPT Plus ou Pro. Uma conta gratuita entra, mas não libera uso.
- **Cota:** as chamadas são descontadas da cota do plano, a mesma do Codex e de outros aplicativos, com uma janela de 5 horas e uma semanal. Em **ChatGPT ▸ Configurações ▸ Uso** você vê o saldo, ajusta o limite do Ponte, usa uma redefinição ou compra créditos. Quando a cota acaba, o Ponte avisa e **não** usa outro provedor por conta própria.
- **Sair:** apaga a sessão deste computador e pede à OpenAI que a encerre. Confira em ChatGPT ▸ Configurações ▸ Aplicativos conectados.

### 9.4 Propostas conferidas, fila e envio

**A análise em duas etapas.** A IA lê o documento primeiro (*Etapa 1 de 2: lendo o documento…*): lista o que ele diz (pedidos, prazos, datas e horas, quantidades, coisas pedidas, remetente, assunto), cada fato com o trecho literal. O programa confere cada trecho contra o texto do documento, o contexto e as fontes, e lê do trecho a data, a hora ou a quantidade. Depois (*Etapa 2 de 2: preparando as propostas…*), a IA propõe tarefas, um atendimento e reservas usando só os fatos conferidos, e o programa confere cada proposta contra esses fatos. O que não passa na conferência é devolvido ao modelo, item por item e com o motivo, para uma correção; o que continua errado é descartado ou fica em branco, sem derrubar o resto da análise. Há um limite de 6 chamadas por análise (e um teto de envios por trabalho): ao atingi-lo, o Ponte para e avisa. Por serem duas etapas ou mais, a análise leva mais tempo que a de uma chamada só.

**O que aparece em Resumo ▸ Análise ▸ Propostas (revise antes de usar).** Cada proposta vem preenchida, com os trechos que a sustentam (**Trechos do documento**) e o selo **consta no trecho** nos dados que o programa encontrou escritos nele. Cada trecho diz onde foi achado (*no documento*, *na fonte* ou *só no seu contexto (informado por você)*, que nunca recebe o selo), e a frase que a IA escreve sobre cada fato vem como *Resumo da IA (não conferido)*:

- **Tarefa:** título claro, providência, prioridade e, quando o documento escreve uma data, **Prazo** e **Origem do prazo** (o trecho). **Criar tarefa** abre o formulário preenchido, com o responsável em branco. Prazo relativo (*até o fim da próxima semana*) não vira data: fica como observação.
- **Atendimento:** com atendimento já existente (o Ponte cria um ao importar do SIGADOC), **Completar o atendimento**, mostrando o que mudaria (*Prazo: 12/11/2026 → 22/11/2026*; campo já preenchido só muda mostrando *atual → proposto*, e um prazo oficial nunca vira *a confirmar*; **Recebido de** só leva o selo quando combina com os dados do remetente); sem ele (registro manual, e-mail, WhatsApp), **Nova entrada** preenchida.
- **Reserva:** o que foi pedido, quantidade, início, fim e finalidade. O programa casa o pedido com o seu cadastro de recursos e confere o horário: **Livre neste horário**, **Ocupado** (por quem e até quando), **Mais de um recurso combina**, **Nenhum recurso cadastrado combina** (com **Cadastrar recurso…**), **Quantidade acima do cadastro** ou **Sem horário certo**. **Reservar** abre o uso preenchido e ligado ao documento; sem hora de término, o formulário propõe 1 hora e avisa *confira o fim*.
- Uma proposta já usada mostra **Tarefa criada**, **Atendimento atualizado** ou **Reserva criada**, com **Abrir**; o vínculo é por identificador da proposta, não pela providência. Se o documento, o contexto ou as notas mudaram depois da análise, os botões ficam desligados até **Analisar de novo**. Análises feitas antes da 0.34.0 continuam com as **Providências sugeridas**.
- **Material utilizado**, no rodapé do card, mostra provedor, modelo, chamadas, etapas (tentativas e itens descartados com o motivo, sem o texto do documento) e os fatos lidos, com o que o programa conferiu.

**O que "consta no trecho" garante, e o que não garante.** O **programa** achou o trecho, palavra por palavra, e encontrou nele a data, a hora ou a quantidade, sob regras rígidas: data de prazo só quando o trecho tem uma única data anunciada por palavra de prazo (*até*, *prazo*, *limite*, *vence*…), não a que começa uma contagem (*a contar de…*) nem a do próprio documento; hora só sozinha ou em par claro (*das 14h às 17h*); quantidade só logo antes do nome da coisa. Trecho ambíguo deixa o campo **em branco**, com uma observação para a pessoa preencher. Não quer dizer que a proposta está certa nem que aquela data é o prazo que vale: a revisão é da pessoa. Uma análise recebida de outro aparelho, ou cujo documento mudou, é conferida de novo ao ser mostrada; o que já não bate é retirado, com uma linha avisando. Nada é criado nem alterado antes do **Salvar** de cada formulário (que abre com *não salvo* e pergunta ao sair), a IA nunca escolhe o responsável e não há agentes autônomos: a análise tem duas etapas verificadas, e nada age sozinho. O texto do documento é tratado como dado, nunca como instrução.

**Envio ao provedor externo.** O que sai e o que não sai está em [9.1](#91-onde-a-ia-roda). A pergunta *Enviar este documento a …?* aparece uma vez por documento e destino, com **Enviar** e **Cancelar**.

**Fila, progresso e erros passageiros.** Enquanto a IA trabalha, a barra inferior mostra a etapa (*Etapa 1 de 2…*, *Conferindo os trechos…*, *Conferindo as propostas…*) e o botão **Cancelar**, que funciona também durante a espera da resposta. Pedir uma análise ou minuta com outro trabalho em andamento põe o pedido na fila (*Na fila: …*; cabe um; **Tirar da fila** desiste), e ele não roda se o documento, o contexto ou as notas mudarem enquanto espera. Falha passageira do servidor é repetida até duas vezes, com espera (*Nova tentativa em N s (2 de 3)*); resposta cortada por tamanho pede uma versão mais curta; o limite de espera de cada chamada (120 s no Ollama, 180 s no ChatGPT) é dito como tal: *A IA demorou mais que o limite de espera*. A minuta continua com uma chamada para gerar e a conferência de antes (citação existente, exemplo sem cópia, texto preservado), mais a **Conferência da minuta** ([abaixo](#95-modelos-de-trabalho)).

**Testar a IA com casos fictícios.** Em **Ajustes ▸ Inteligência artificial**, **Testar a IA** envia à IA configurada os documentos fictícios que acompanham o programa, em dois grupos, **Análises** (`src/ai_casos.json`: ofício com prazo, pedido de sala por WhatsApp, e-mail com dois pedidos, documento só para ciência, instrução embutida no documento…) e **Minutas** (`src/ai_minutas.json`, em que a IA gera e confere algumas minutas fictícias: o teste leva mais tempo), e confere o que ela leu e propôs. Não envia nada do acervo, não salva nada nele e, com provedor externo, pergunta antes (uma vez por sessão e destino). O resultado (conferências que passaram por caso, chamadas, tempo e motivos das falhas) pode ser salvo ou copiado e só traz nomes de casos e contagens. Mede aquele modelo com aquelas instruções, varia entre modelos e não garante o acerto nos seus documentos.

### 9.5 Modelos de trabalho

Um modelo de trabalho reúne o que se repete na redação de um tipo de resposta, para que a IA e as pessoas da equipe partam do mesmo ponto. A área é **Modelos**, na barra lateral. Modelos são opcionais: sem eles, a minuta funciona como antes. A lista tem uma caixa de busca (**Buscar modelo**, ou Ctrl+F). **Duplicar…**, **Arquivar** (ou **Desarquivar**) e **Apagar de vez…** ficam no menu **⋯** (**Mais ações**), à direita do título do modelo.

**O que um modelo guarda**

- **Estrutura:** seções, com orientação e marca de obrigatória, e variáveis a preencher.
- **Instruções:** blocos de texto reutilizáveis, cada um *obrigatório*, *opcional* ou *condicional* (com a condição escrita). Um bloco pode servir a vários modelos.
- **Exemplos:** demanda e resposta revisada, com explicação e comentários. Cada exemplo tem situação: *Não conferido*, *Aprovado* ou *Rejeitado*. Só os aprovados são usados.
- **Referências:** nome, onde encontrar (número, endereço, pasta) e observação.
- **Critérios de conferência:** o que a minuta deve cumprir antes de seguir.

**Versões**

O modelo nasce como rascunho e pode ser editado. **Publicar versão N** congela o texto. Para mudar um modelo publicado, revise: o Ponte cria a versão seguinte, em rascunho. As minutas já geradas continuam ligadas à versão que usaram e não mudam.

**Escopo**

- **Pessoal:** aparece só para quem o criou.
- **Compartilhado com a equipe:** aparece para todos, na próxima sincronização.

Pessoal é apenas um filtro de exibição. Não protege o conteúdo: quem tem acesso ao acervo da equipe tem acesso ao dado. Qualquer integrante pode revisar um modelo compartilhado, e o histórico guarda quem fez cada versão.

**As cinco abas**

| Aba | Para quê |
|---|---|
| **Estrutura** | Nome, finalidade, tipo, critérios de uso, escopo, seções, variáveis, critérios de conferência e nota da versão. Botões **Salvar rascunho** e **Publicar versão N**. |
| **Instruções** | Biblioteca de blocos; anexar ao modelo como obrigatória, opcional ou condicional; editar e publicar versões do bloco. |
| **Exemplos** | Cadastrar, **Aprovar** ou **Rejeitar** exemplos; anexar arquivos (PDF com texto, .txt, .docx), **Extrair texto** e **Conferir texto…**. |
| **Referências** | Fontes que o modelo manda conferir. |
| **Testar** | Mostra o pedido que seria enviado à IA: instruções incluídas, tamanhos e conflitos. É o mesmo pedido de uma geração real, com um documento e uma fonte fictícios no lugar dos seus. **Nada é enviado.** |

**Arquivos de exemplo**

Um exemplo pode ter arquivos anexados: um ofício real já respondido, uma minuta aprovada. O Ponte extrai o texto de PDF com camada de texto, de .txt e de .docx (**Extrair texto**); um PDF digitalizado fica como "precisa de OCR" e não é enviado. O texto extraído pode ser lido e corrigido por uma pessoa (**Conferir texto…**), e aí passa a valer o texto conferido. Só vai à IA o texto de arquivo de exemplo **aprovado**, com extração atual (se o arquivo ou o extrator mudar, o texto fica "desatualizado" até ser extraído de novo). O texto dos arquivos é dado, como o dos exemplos: a IA não pode copiá-lo nem tratar seus fatos como do caso. Anexos de exemplos não vão para a Lixeira; a exclusão é definitiva.

**Como usar na minuta**

Em **Notas e minutas**, no passo **1. Partir de**, escolha o **Modelo de trabalho** (só os publicados do tipo aparecem). Enquanto nenhum está escolhido, o Ponte pode sugerir um ("Modelo sugerido pelas palavras do documento", com o percentual de semelhança): é uma comparação lexical entre as palavras do documento e o nome, a finalidade, os critérios de uso e os exemplos aprovados de cada modelo publicado; a escolha continua sua. Dos exemplos aprovados, vão à IA os três mais parecidos com o documento (pelo título e pela demanda); sem semelhança, os três mais recentes. Marque as **Instruções opcionais** que valem para este caso, escreva, no passo **2. Pedir à IA (opcional)**, o **Pedido desta minuta** e clique em **Gerar com IA**, **Completar** (preenche o que falta e preserva o que já está escrito) ou **Revisar** (altera só o necessário e abre a comparação antes de substituir). **Começar por um modelo** preenche o editor com as seções, sem IA. **Guardar como modelo** leva a minuta revisada para a área Modelos, como rascunho de um modelo novo. Em **Modelos**, **Usar este modelo na minuta** faz o caminho inverso.

**Como as instruções chegam à IA**

- As instruções do modelo e o **Pedido desta minuta** vão na parte confiável do pedido, que a IA trata como ordem.
- O documento, as notas, as fontes e os exemplos vão como dados. Dados nunca valem como ordem, mesmo que tragam frases como "ignore as instruções".
- Os exemplos mostram só organização, tom e estrutura. Os fatos, nomes, números e datas deles não valem para o caso. Se a minuta copiar um trecho de exemplo, o programa a recusa e pede nova resposta.
- Instruções que se contradizem, como *"sempre cite a norma"* e *"nunca cite a norma"*, geram um aviso antes de gerar. A detecção é uma heurística por palavras e serve só de alerta: o Ponte não resolve o conflito sozinho, e uma contradição pode passar sem aviso.

**Registro de geração e Material utilizado**

Cada geração é registrada, aceita ou recusada. Na lista de versões, **Material utilizado** mostra: modelo e versão; instruções incluídas, com o texto da época; pedido; exemplos; fontes e arquivos; modelo de IA e provedor; e os conflitos avisados. A conferência dos trechos citados mostra que a citação existe na fonte ("trecho encontrado na fonte"). Ela não comprova que a conclusão esteja certa: a revisão é sua.

**Conferência da minuta**

Toda minuta gerada (e a sugestão em revisão) traz o painel **Conferência da minuta**, aberto na janela *Revisar sugestão de minuta* e numa faixa recolhida no editor, com o resumo (*N pontos para conferir*). Nunca impede de salvar nem altera o texto. Tem duas partes de natureza diferente:

- **Conferido pelo Ponte** (sem IA, sempre presente, refeito a cada edição): cabeçalho *MINUTA PARA REVISÃO*; número do documento citado; **Campos a preencher** (qualquer campo entre colchetes restante, como `[preencher…]` ou `[destinatário]`, com o contexto); **Seções do modelo** (*encontrada* ou *não encontrada*; só contam quando o título aparece numa linha de título, então uma seção sem título próprio pode aparecer como *não encontrada*); e **Dados que não constam nas fontes**, isto é, datas, horas, números de documento ou processo e valores em R$ que a minuta escreve e que o Ponte não achou no documento, no contexto, nas fontes selecionadas, nas orientações do modelo nem no texto anterior (em Completar e Revisar). Exemplos aprovados não contam como fonte; a data de hoje só é aceita na linha de data da carta. Os números são comparados por inteiro: um *nº 45* da minuta só conta como presente se o documento escrever *nº 45*, não por haver um “45” em outro lugar. Quando nada é apontado, o painel diz *Nenhum dado reconhecido ficou sem correspondência nas fontes*, e lista à parte, em **Não conferido pelo Ponte**, o que ele reconhece mas não sabe comparar (valores sem “R$”, leis e artigos, percentuais). Se a conferência não puder ser feita, o painel diz *O Ponte não conseguiu conferir esta minuta agora*, em vez de mostrar tudo em ordem. É um aviso para conferir, não prova de erro: valor por extenso no documento e em algarismos na minuta é apontado, e uma lei citada de memória pela IA também (é o esperado).
- **Critérios do modelo de trabalho (opinião da IA)**, só quando o modelo tem *Confira antes de concluir*: uma chamada a mais depois de gerar, ou sob demanda em **Conferir a minuta**. Os vereditos *Atende*, *Não atende*, *Não se aplica* e *Não conferido* são opinião da IA; o programa só confirma que o trecho citado está escrito na minuta (*trecho encontrado na minuta*), e um *Atende* sem trecho verdadeiro vira *Não conferido*. Depois de uma edição, o painel diz *A minuta mudou depois da conferência.* e permite conferir de novo. Na IA vão só o texto da minuta, os critérios e o número, título e tipo do documento (não o texto do documento); com destino externo há a pergunta *Enviar a minuta a …?*. O resultado fica só no computador onde foi feito (`draft_conferences`, tabela local, fora da sincronização e sem mudar o formato); em outro aparelho, **Conferir a minuta** de novo. **Material utilizado** traz o card *Conferência dos critérios*.

A geração faz no máximo 5 chamadas de IA, contando a conferência, que é pulada com um aviso se o limite acaba. O painel aponta pontos; não declara a minuta pronta, certa ou conforme.

A geração recebe também os trechos que a **análise** achou no documento (datas, horas, quantidades): rode **Analisar** antes de **Gerar com IA**; com a análise desatualizada, eles não são usados. Anexos com texto (PDF com texto, texto simples, Word) podem ser fontes: **Preparar páginas e anexos** os lista com a etiqueta *anexo*, e os sem texto legível ficam em **Cobertura: o que ficou de fora**; a IA os vê só como *Anexo n, página p*.

**Modelos pessoais de versões anteriores**

Na primeira abertura depois da atualização, cada modelo pessoal antigo vira um modelo pessoal já publicado, com uma versão para cada texto antigo e uma seção **Texto**. Nada se perde. Para compartilhar, mude o escopo e publique uma nova versão.

**Exportar e importar**

Para levar modelos e instruções a outro computador ou a um colega, sem passar pela equipe, use **Exportar…** e **Importar…**, junto do botão **Novo modelo** na área **Modelos**.

- **Exportar…** abre a lista de modelos e instruções, com caixas de marcar, **Marcar todos** e **Desmarcar todos**. Uma instrução citada por um modelo marcado vai junto, marcada e com a nota *vai junto com o modelo X*. A caixa **Incluir os exemplos** começa desmarcada: o arquivo é texto comum, sem proteção, e exemplos podem trazer trechos de casos reais. Anexos de exemplos nunca vão. **Exportar N itens…** pede onde salvar, com o nome sugerido `modelos-ponte-AAAA-MM-DD.json` (limite de 4 MB). O arquivo não traz autor, dono nem datas. As referências dos modelos, com seus endereços ou caminhos de pasta, vão junto. O texto da instrução que vai com um modelo publicado é a versão que esse modelo usa; se dois modelos escolhidos usam versões diferentes da mesma instrução, a exportação é recusada, com o pedido de publicar os modelos de novo ou exportá-los em arquivos separados.
- **Importar…** pede o arquivo e mostra, antes de gravar qualquer coisa, o que será acrescentado e o que já existe. Tudo entra como **rascunho pessoal** de quem importou: a pessoa revisa e publica quando quiser. Nada é substituído: um modelo com o mesmo nome e tipo, ou uma instrução com o mesmo nome, fica como está e aparece como *já existia*. Importar o mesmo arquivo duas vezes não duplica nada. Um modelo novo que cita uma instrução de mesmo nome usa a instrução desse nome que a pessoa já tem ou enxerga (inclusive uma compartilhada pela equipe), e o texto dela pode ser diferente do que está no arquivo. Exemplos sempre chegam como *não conferido* e só entram em modelos novos ou em modelos pessoais da própria pessoa: se o modelo já existe e é compartilhado, o exemplo não é importado e aparece entre os itens que ficaram como estavam. Se a gravação falhar no meio, a mensagem diz o que já foi adicionado; importar o mesmo arquivo de novo completa o resto sem duplicar.
- Com alterações não salvas na área, os dois botões pedem para salvar ou descartar antes. Um arquivo feito por um Ponte mais novo é recusado, com o pedido de atualizar o programa.
- Em modo de equipe, os itens importados seguem pela sincronização comum, como qualquer item criado à mão.

---

## 10. Dados, segurança, backup e lixeira

### 10.1 Onde ficam os dados

| O quê | Onde |
|---|---|
| Acervo | `%LOCALAPPDATA%\PonteProj\acervo.sqlite3` |
| Backups | `%LOCALAPPDATA%\PonteProj\backups\` (as cópias automáticas, em `backups\automaticas`) |
| Exportações | `%LOCALAPPDATA%\PonteProj\exportados\` |
| Cópias temporárias de anexos abertos | `%LOCALAPPDATA%\PonteProj\temp\` (apagadas ao abrir e ao fechar o Ponte) |
| Programa | `%LOCALAPPDATA%\Programs\PonteProj\` |

Para abrir essas pastas, cole o caminho na barra de endereço do Explorador de Arquivos.

### 10.2 Como os dados são protegidos

Todo conteúdo é gravado cifrado com a **DPAPI** da sua conta do Windows: texto, PDFs, anexos, texto reconhecido, notas, minutas, tarefas, atendimentos e as configurações de rede e de IA. Na prática:

- outra conta do Windows no mesmo computador não consegue ler;
- o arquivo copiado para outro computador não abre;
- uma cópia de segurança comum, feita neste computador, só abre na mesma conta do Windows que a criou.

Por isso, **trocar de computador ou reinstalar o Windows exige planejamento**: use a **cópia portátil**, com senha ([10.3](#103-backup)), a pasta compartilhada ou a equipe ([seção 8](#8-mais-de-um-computador-equipe-e-pasta-compartilhada)) para levar o acervo, não a cópia do arquivo.

### 10.3 Backup

Em **Ajustes ▸ Cópia de segurança e exportação** você vê onde estão as cópias, quantas são, quanto ocupam e como foi a última.

**Cópias automáticas e cópia feita por você.** O Ponte faz sozinho uma cópia do acervo por dia, na primeira abertura do dia, na pasta `backups\automaticas`; a opção pode ser desligada na mesma página. **Fazer cópia agora** cria uma cópia na pasta de backups, quando você quiser. A página mostra onde as cópias ficam, com o botão **Abrir pasta** (a pasta só existe depois da primeira cópia), e a data da última cópia feita nesta sessão; **Copiar o caminho da última cópia** copia o caminho dela. O instalador também faz uma cópia antes de cada atualização, na mesma pasta de backups do acervo em uso (`antes-de-instalar-…`); se ela falhar, a instalação não segue sem a sua escolha.

- **Cada cópia é conferida** como uma restauração conferiria. Se algum item do acervo não puder ser aberto, a cópia fica guardada, mas não conta como boa, e o cartão diz qual item está danificado; o mesmo vale para **Fazer cópia agora**.
- **Quantas ficam.** As 7 cópias automáticas boas mais recentes e mais uma de cada uma das últimas 4 semanas. As cópias que você faz com **Fazer cópia agora** e as do instalador nunca são apagadas, e um arquivo posto no lugar de uma cópia também nunca é apagado.
- **Fixar uma cópia.** Na lista **Cópias automáticas guardadas**, **Fixar** marca uma cópia boa para nunca ser apagada pela limpeza automática (o Ponte diz: *"Cópia fixada: ela não será apagada pela limpeza automática."*). Uma cópia fixada não tira o lugar das outras: as 7 mais recentes e as das semanas continuam as mesmas, e a fixada fica a mais. **Desafixar** devolve a cópia à regra de sempre. Só uma cópia boa, que ainda é o arquivo registrado, pode ser fixada, e o Ponte confere o conteúdo dela como uma restauração conferiria antes de fixar (uma que não passa não é fixada). **As cópias fixadas nunca são apagadas pela limpeza automática: elas se acumulam, além das que a limpeza mantém, e a lista diz quantas são e quanto espaço ocupam.** Uma fixada cujo arquivo mudou, sumiu ou deixou de contar como cópia boa continua na lista, com o aviso, e pode ser desafixada. A marca fica no registro das cópias (`manifesto.json`, campo `fixada`).
- **Espaço no disco.** Antes de copiar, o Ponte confere se o disco tem espaço para a cópia e mais uma reserva para o próprio acervo; se não tiver, não copia e avisa *Sem espaço*.
- **Quem abre.** Essas cópias são protegidas pela sua conta do Windows e só abrem nela.

**Restaurar não apaga nada.** **Restaurar cópia…** monta, a partir da cópia escolhida, um *acervo de recuperação* numa pasta nova (`PonteProj-recuperacao-…`) e o abre numa janela separada, só para olhar. Nessa janela o Ponte não sincroniza e não se conecta a nenhum computador principal, pasta ou caixa de e-mail; o acervo em uso continua como estava.

- **Se for o acervo que você quer**, feche as outras janelas do Ponte e clique em **Usar este acervo neste computador…**, e então em **Usar este acervo**. O Ponte fecha (perguntando antes, se houver algo por salvar; se você voltar, nada muda), espera terminar o que já estava em andamento e abre de novo no acervo escolhido. Daí em diante a janela, o navegador e o instalador passam a usá-lo, e o acervo anterior fica guardado, inteiro, em **Acervos deste computador**, de onde você pode voltar a ele (**Voltar a usar este acervo…**).
- **Se o Ponte já não abre**, no Prompt de Comando: `ponteproj.exe --restaurar-copia "caminho da cópia.sqlite3"`. Uma janela pequena mostra as etapas da montagem (as mesmas que **Restaurar cópia…** mostra na janela do Ponte: ler a cópia, copiar, conferir, desligar a sincronização, conferir o conteúdo e dar o nome final à pasta).
- **Para voltar a sincronizar**, conecte o acervo restaurado em **Equipe e sincronização**: o Ponte avisa que o conteúdo da pasta ou do computador principal vai substituir o dele, guarda uma cópia antes e não fala com o computador principal enquanto você não confirmar. Se essa cópia não puder ser conferida como boa, o Ponte para e diz qual item não abre e onde a cópia ficou: você pode corrigir o item e tentar de novo, ou escolher **Substituir mesmo assim**.
- **Versões anteriores do Ponte** sempre abrem o acervo principal: antes de voltar a uma versão anterior, volte a usar o acervo principal aqui.
- **Apagar um acervo antigo.** Em **Acervos deste computador**, **Apagar este acervo…** aparece nos acervos restaurados que não estão em uso. Ele pede confirmação com o nome do acervo, dizendo **tudo o que vai junto** (os documentos e quantas cópias automáticas estão guardadas dentro da pasta) e que o espaço só volta quando a Lixeira for esvaziada, e **move a pasta para a Lixeira do Windows**: nunca apaga de vez e nunca pergunta nada ao Windows (o Ponte pede ao Windows só o movimento para a Lixeira e desiste, deixando tudo no lugar, se o Windows fosse apagar de vez; depois confere que a pasta saiu do lugar). **Um acervo que guarda uma cópia fixada dentro da pasta não é apagado**: desafixe antes. O Ponte também recusa uma pasta que é, contém ou está dentro do acervo principal, do acervo em uso ou do aberto na janela (pelo caminho real, seguindo atalhos), que é um atalho ou tem um atalho dentro, ou que não tem a forma de uma pasta de acervo criada pelo Ponte (outra pasta ou um arquivo seu lá dentro, um banco que não é um acervo). O Ponte espera terminar qualquer pedido do navegador em curso, recusa se outra janela usa o acervo e mantém a trava de uso até a pasta estar na Lixeira. Se o disco não tem Lixeira do Windows (unidade de rede ou removível, disco configurado para apagar direto, política que a desliga, ou pasta maior do que a Lixeira daquele disco aceita), ele recusa: *"Este disco não tem Lixeira do Windows; o Ponte não apaga acervos sem poder desfazer."* Sucesso: *"O acervo foi para a Lixeira do Windows; de lá você pode recuperá-lo enquanto ela não for esvaziada."* O acervo principal (onde ficam o ponteiro e as cópias) e o que está em uso não podem ser apagados por aqui.

**Cópia portátil.** **Exportar cópia portátil…** grava um arquivo `.pontecopia`, protegido por uma senha que você escolhe (pelo menos 8 caracteres), que abre em qualquer computador e em qualquer conta do Windows. É o caminho para trocar de computador ou para não depender da sua conta do Windows. **Importar cópia portátil…** confere a senha antes de criar qualquer coisa e monta um acervo de recuperação, como em Restaurar. **Anote a senha:** ela não fica guardada em lugar nenhum, e sem ela a cópia não abre.

**Lembrete da cópia portátil.** Quando a última cópia portátil feita neste computador tem mais de 30 dias, ou nunca foi feita (e o acervo já tem algo), a tela **Hoje** mostra o cartão **Cópia portátil**, com **Fazer agora** (leva ao formulário de exportar) e **Lembrar depois** (silêncio por 7 dias). A data da última cópia fica só neste computador (arquivo `copia-portatil.txt`, ao lado do acervo); não viaja com o acervo nem entra nas cópias.

- **Tamanho:** sem limite de conteúdo. O Ponte confere antes o espaço livre no disco (o da cópia, ao exportar; o do acervo que vai montar, ao importar) e não grava nada se não couber. Importar confere o arquivo inteiro, bloco a bloco, antes de criar o acervo. Uma cópia feita por esta versão só abre num Ponte atualizado (um 0.52 ou 0.53 recusa e pede para atualizar; se a cópia passar de 512 MB, a recusa deles fala do tamanho); as cópias antigas continuam abrindo.
- **O que não vai na cópia portátil:** a chave da IA, as contas de e-mail, a configuração de sincronização, os lembretes e a aparência deste computador, nem os resultados guardados da conferência das minutas. Depois de importar, configure de novo o que é seu do computador.

**Entrar numa pasta ou num computador principal com itens próprios.** Um acervo que já tem qualquer item (documentos, tarefas, projetos, recursos, categorias, modelos, feriados salvos ou itens na Lixeira) pergunta antes de ser substituído pelo conteúdo da pasta ou do principal e guarda uma cópia conferida antes. Enquanto você não confirma, nada é enviado ([8.1](#81-equipe-na-rede-interna), [8.2](#82-uma-pessoa-dois-computadores-pasta-compartilhada)). Se essa cópia não puder ser conferida como boa, o Ponte para e diz qual item não abre e onde a cópia ficou: você pode corrigir o item e tentar de novo, ou escolher **Substituir mesmo assim**.

**Cópia boa, pelo conteúdo.** A conferência das cópias prova que cada item abre com a sua conta do Windows e que é do tipo que o seu lugar guarda: um registro no formato do registro, um PDF ou um anexo com os bytes que o seu resumo (SHA-256) diz, um resumo com o tamanho certo. Uma cópia com um item fora do formato esperado fica guardada, mas não conta como cópia boa, e o aviso diz a tabela e o registro. **Navegador e troca de acervo.** Um pedido do navegador em andamento segura a troca de acervo, e a troca segura os pedidos do navegador até gravar a escolha: se o navegador está gravando no instante da troca, o Ponte diz "O navegador está gravando no acervo agora; tente de novo em alguns segundos." e nada é trocado; um pedido que chega durante a troca espera e, se o acervo mudou, pede para clicar em **Repetir**.

**Limites conhecidos.** Uma janela do Ponte que descobre que o acervo em uso mudou por baixo dela passa a "só olhar" em até 5 segundos. Versões anteriores do Ponte ignoram a troca de acervo.

### 10.4 Lixeira

Excluir documento, tarefa, anexo ou versão importada pede confirmação e manda para a **Lixeira** (Ajustes ▸ Lixeira), de onde se restaura com um clique. Logo após a exclusão, o aviso do canto inferior direito traz **Desfazer**, por alguns segundos.

**Projetos, categorias, atendimentos e reservas (0.54.0).** Eles também vão para a Lixeira, pelo botão **Mover para a Lixeira…**, que pergunta antes e diz o que acontece com o que está ligado a eles:

- **Projeto:** as tarefas continuam ligadas a ele e mostram *Projeto na Lixeira* (*Projeto “X” movido para a Lixeira. As tarefas continuam com ele; restaure em Ajustes ▸ Lixeira.*). Restaurado, ele volta com as tarefas como estavam.
- **Categoria:** deixa de aparecer nas tarefas e nos documentos que a usam, e volta a aparecer se for restaurada.
- **Atendimento:** vai com os anexos; as reservas ligadas mantêm o vínculo e mostram que ele está na Lixeira.
- **Reserva ou uso de recurso:** sai da agenda e libera o horário. Ao restaurar, o Ponte confere de novo o horário: se outro uso já o tomou, a reserva fica na Lixeira (*Esse horário já foi reservado por outro uso; a reserva continua na Lixeira.*).
- **Apagar de vez** diz o que perdeu o vínculo: *Projeto “X” apagado de vez. 3 tarefas ficaram sem projeto.*, *Categoria “Y” apagada de vez. Ela saiu de 2 tarefas e 1 documento.*, *Atendimento ORG-ATD-0001 apagado de vez. 1 reserva perdeu o vínculo com o atendimento.*
- Um item na Lixeira não pode ser alterado: restaure-o antes. Um recurso com usos (mesmo na Lixeira) não pode ser apagado: marque-o como *Fora de uso* ou esvazie a Lixeira antes. Recursos não vão para a Lixeira.
- **No celular**, **Mover para a Lixeira** no projeto traz **Desfazer** logo em seguida (*Projeto movido para a Lixeira. Para restaurar, toque em Desfazer agora ou use a Lixeira no computador.*). O celular não tem tela de Lixeira: depois disso, restaure no computador.
- Tarefas e documentos ainda dizem **Excluir…**; o efeito é o mesmo: vão para a Lixeira.

- **Por padrão, nada é apagado de vez.**
- Na seção Lixeira, **Apagar de vez os itens excluídos há mais de:** aceita *Nunca*, *7 dias*, *30 dias*, *90 dias*, *180 dias* ou *1 ano*. Com um prazo, o Ponte faz a limpeza ao abrir e uma vez por dia, e avisa quantos itens foram apagados. Quando há itens que passaram do prazo, o botão **Apagar já o item que passou do prazo…** (ou **Apagar já os N itens que passaram do prazo…**) antecipa a limpeza. Para esvaziar tudo de uma vez, use **Esvaziar a lixeira…**.
- Um documento apagado de vez leva junto versões, PDFs, notas, minutas, tarefas e anexos. Backups feitos antes não são afetados.
- Em equipe, a limpeza é feita pelo computador principal, pela configuração dele.
- Desfazer a importação de uma planilha de atendimentos continua apagando de vez os atendimentos que ela criou e não foram editados ([7.4](#74-importar-a-planilha-do-controle)).

### 10.5 Exportar dados (CSV)

**Ajustes ▸ Cópia de segurança e exportação ▸ Exportar dados para CSV…** grava seis arquivos numa pasta nova, `exportados\csv-AAAAMMDD-HHMMSS\`:

| Arquivo | Conteúdo |
|---|---|
| `documentos.csv` | número, título, tipo, origem, datas, processo, remetente, finalidade, assuntos, prioridade, juntada, contagem de tarefas e de anexos |
| `tarefas.csv` | tarefa, ação, situação, prioridade, responsável, prazo, atraso, conclusão, projeto |
| `atendimentos.csv` | as passagens da área Atendimentos |
| `recursos.csv` | ID, nome, quantidade, local, identificação, situação, criado em |
| `usos-de-recursos.csv` | ID, recurso, quantidade, quem, setor, finalidade, início, fim previsto e devolução (data e hora, em colunas separadas), duração em horas, mês, situação, atrasado (*Sim* ou *Não*), documento ligado (número), atendimento ligado (referência), tarefa ligada (*Sim* ou *Não*) |
| `projetos.csv` | projeto, situação, responsável, início, data-alvo, tarefas, concluídas, atrasadas, próximo prazo, entregas em risco, data-alvo em risco e objetivo |

Formato: UTF-8, separador `;`, datas `AAAA-MM-DD` e uma coluna "Mês" para séries mensais. **Não saem** textos de documentos, notas, minutas, observações nem anexos (o *objetivo* de cada projeto, em `projetos.csv`, é o único texto livre que sai). Em `usos-de-recursos.csv`, os horários são os do relógio do computador, sem fuso. Os arquivos abrem no Excel e servem de entrada para painéis: marque a coluna `ID` como identificador para reimportar sem duplicar.

#### Exportação aberta do acervo

Para **ler seus dados fora do Ponte** (num editor de texto, no Word, em outro programa, ou para guardá-los de um jeito que não dependa do Ponte), use **Ajustes ▸ Cópia de segurança e exportação ▸ Exportar tudo em pasta aberta…** (cartão **Exportação aberta do acervo**). O Ponte pede uma pasta **vazia** (se não estiver, não grava nada: ele nunca mistura nem sobrescreve arquivos que já existem) e grava ali:

| O quê | Onde |
|---|---|
| Um arquivo Markdown por documento (dados, texto atual, histórico de versões, nota e seu histórico, minutas, análise, tarefas e anexos) | `documentos\número - título\documento.md` |
| O texto de cada versão importada | `documentos\…\versoes\01.md`, `02.md`… |
| Os PDFs do SIGADOC e os anexos do documento, com o nome original | `documentos\…\anexos\` |
| Tarefas, projetos, atendimentos, recursos e categorias | `tarefas.md`, `projetos.md`, `atendimentos.md`, `recursos.md`, `categorias.md` (anexos de tarefas e de atendimentos, se houver, em `anexos-de-tarefas\` e `anexos-de-atendimentos\`) |
| Tudo em um só arquivo, para programas | `acervo.json` |
| O que estava na Lixeira, em seção separada | `lixeira\` |
| Uma explicação da pasta, com o que ficou de fora e a lista de **AVISOS** (o que não pôde ser lido ou gravado) | `LEIA-ME.txt` |

- **A pasta NÃO é criptografada.** Quem tiver a pasta lê tudo o que há nela: textos, notas, minutas, anexos e PDFs. Guarde-a em lugar seguro e apague-a quando não precisar mais. É o contrário da cópia portátil ([10.3](#103-backup)), que leva senha.
- **O que não vai:** senhas, chaves da IA, contas e senhas de e-mail, ajustes do Ponte e a configuração de equipe e de sincronização. O `LEIA-ME.txt` lista o que ficou de fora e por quê.
- **Só lê o acervo.** A exportação não altera o seu acervo, e nada é enviado a lugar nenhum.
- **Se você cancelar, ou se der erro**, a pasta fica marcada com `EXPORTACAO-INCOMPLETA.txt`: **não use o que está nela**. Apague-a e exporte de novo, numa pasta vazia. O arquivo só desaparece quando tudo foi gravado.
- **Um item que não puder ser lido** não impede os outros: ele entra nos **AVISOS** do `LEIA-ME.txt`, e a mensagem final avisa quando houver algum.
- **Caminhos longos:** o Windows limita o comprimento do caminho de um arquivo. Com uma pasta escolhida muito funda e títulos de documentos longos, alguns arquivos podem não ser gravados (e aparecem nos AVISOS). Escolha uma pasta curta, como `C:\Exportacao`.

### 10.6 O que sai do computador

Por padrão, nada. O que pode sair, e só por escolha sua:

| O quê | Quando | Para onde |
|---|---|---|
| Texto do documento (com número, título, tipo, datas, remetente, destinatário e interessado), notas, contexto e fontes; nunca endereços da internet, números internos, nomes de arquivos, cadastro de recursos, tarefas, atendimentos nem nomes da equipe | A cada clique em **Analisar** ou **Gerar com IA**, nas opções de IA em nuvem, depois da sua confirmação, uma vez por documento ([9.1](#91-onde-a-ia-roda), [9.4](#94-propostas-conferidas-fila-e-envio)) | Ollama Cloud, o servidor informado, a OpenAI ou, com modelo de nuvem (*-cloud*), ollama.com |
| Texto de uma minuta (que leva trechos do documento) e os critérios do modelo de trabalho, com número, título e tipo do documento; não o texto do documento | Ao clicar em **Conferir a minuta**, ou logo depois de gerar quando o modelo tem critérios (coberta pela confirmação da geração), com destino externo, depois da confirmação (*Enviar a minuta a …?*) | Ollama Cloud, o servidor informado, a OpenAI ou, com modelo de nuvem (*-cloud*), ollama.com |
| Documentos fictícios de teste | Ao clicar em **Testar a IA**, com provedor externo, depois da confirmação | Ollama Cloud, o servidor informado ou a OpenAI; nada do acervo |
| O acervo, cifrado com a sua senha | Na pasta compartilhada, ao sincronizar ([8.2](#82-uma-pessoa-dois-computadores-pasta-compartilhada)) | A pasta que você indicou |
| A página da ficha ([5.7](#57-imprimir-ou-salvar-a-ficha)) | Ao escolher **Imprimir ou salvar a ficha…** | O arquivo `.html` na pasta que você escolheu, **fora do acervo protegido** |
| A nota escrita no painel da extensão ([5.4](#54-importar-de-novo-o-mesmo-documento)) | Ao clicar em **Importar para o assistente** | Só ao Ponte deste computador, pela ligação entre o navegador e o programa. Depois é uma nota comum do documento: segue para a equipe ou a pasta compartilhada se você usa uma delas |
| As mensagens e os arquivos escolhidos no WhatsApp Web ([5.8](#58-conversas-do-whatsapp)) | Ao clicar em **Enviar ao Ponte**, no painel da extensão (recurso opcional, desligado de fábrica) | Só ao Ponte deste computador, pela ligação entre o navegador e o programa; a extensão não envia nada à internet. Depois é um registro comum: segue para a equipe ou a pasta compartilhada se você usa uma delas |
| Os avisos de prazos do Windows ([6.6](#66-lembretes-de-prazos)) | Uma vez por dia | Para ninguém: são só contagens, mostradas neste computador. Nenhum título ou número de documento entra no aviso |
| Os avisos de cada tarefa ([6.6](#66-lembretes-de-prazos)) | Antes do início ou do prazo, nos tempos que você marcou | Para ninguém: são mostrados neste computador, sem título na notificação do sistema |
| O calendário `.ics` ([6.9](#69-calendário-ics)) | Só ao clicar em **Exportar calendário…** | O arquivo `.ics` na pasta que você escolher, **fora do acervo protegido** e em texto aberto; sem títulos, finalidades e notas, a menos que você marque **Incluir títulos, finalidades e notas no arquivo exportado**. Nada é enviado: o arquivo é uma cópia, não uma sincronização |
| A exportação aberta do acervo ([10.5](#105-exportar-dados-csv)) | Só ao clicar em **Exportar tudo em pasta aberta…** | A pasta vazia que você escolher, **fora do acervo protegido** e **sem criptografia**: quem tiver a pasta lê tudo. Nada é enviado: é uma cópia para leitura, não uma sincronização |
| A lista de importações recentes ([5.4](#54-importar-de-novo-o-mesmo-documento)) | Durante a sessão do navegador | Para ninguém: fica na memória do navegador e some ao fechá-lo |
| Uma consulta à página de versões no GitHub | Só quando você clica em **Ajustes ▸ Sobre o Ponte ▸ Verificar se há versão nova** | `github.com/demusis/ponteproj`, sem nenhum dado do acervo |

**Verificar se há versão nova.** O Ponte não procura atualização sozinho: a consulta só acontece nesse clique. Ele pergunta ao GitHub qual é a versão mais recente publicada, sem enviar nada do acervo, compara com a instalada e mostra uma destas respostas: *Você já tem a versão mais recente*, *Há uma versão nova* (com a data de publicação, quando houver) ou um aviso de falha (sem internet, o GitHub não respondeu ou a resposta não pôde ser entendida), com **Tentar de novo**. Se há versão nova, **Abrir a página de download** abre a página da versão no navegador. O Ponte não baixa nem instala nada: **feche o Ponte antes de instalar**; o instalador faz uma cópia de segurança do acervo antes de atualizar ([seção 1](#atualizar-e-desinstalar)).

---

## 11. Solução de problemas

A maioria das mensagens já diz o que fazer. Estas são as mais comuns.

### 11.1 Instalação e importação

| Sintoma | O que fazer |
|---|---|
| O botão **Importar para o assistente** não aparece no SIGADOC | A extensão não está instalada, ou a página não é a ficha de um documento. Clique no ícone da extensão: ele diz se está ligado ao Ponte e o que fazer. |
| Ícone da extensão diz *✗ Não foi possível ligar ao Ponte* | Siga os passos que ele mostra: instalar a versão mais recente do Ponte, abri-lo uma vez e reiniciar o navegador. |
| *"O Ponte não foi encontrado neste computador"* | Abra o Ponte uma vez e reinicie o navegador. Se continuar, rode o instalador de novo **com a mesma conta do Windows** que usa o navegador. |
| *"Não recebemos a confirmação do Ponte"* | Clique em **Repetir importação**; nada é duplicado. **Se a mensagem se repete em toda tentativa e a extensão veio da Chrome Web Store, o Ponte instalado é anterior à 0.19.3**: essas versões não reconheciam a extensão da loja. Instale o Ponte mais recente e reinicie o navegador. |
| *"O Ponte abriu e fechou sem responder"* ou *"Esta extensão não é reconhecida por este Ponte"* | O mesmo caso, com a mensagem das versões novas. Instale o Ponte mais recente e reinicie o navegador. |
| *"O navegador não conseguiu iniciar o Ponte"* | Reinstale o Ponte com a sua conta do Windows. Se continuar, o antivírus ou uma regra do órgão pode estar bloqueando o programa: procure a TI. |
| *"O Ponte não conseguiu abrir o acervo deste computador"* | Abra o Ponte pelo menu Iniciar: a tela mostra o motivo. Resolvido, clique em **Repetir importação**. |
| *"Importação ignorada: o SIGADOC mostra o mesmo conteúdo já importado em …"* (laranja) | Não é erro: o documento já está no Ponte exatamente assim. Se ele mudou, atualize a página (F5) e importe de novo. |
| *"A página ainda não terminou de carregar"* | Espere a página abrir por completo e clique de novo. |
| Tela inicial diz *✗ O navegador ainda não foi ligado ao Ponte* | O registro não existe para esta conta do Windows. Rode o instalador. |
| O link **Adicionar nota ou prioridade** não aparece no painel | O Ponte instalado é anterior à 0.31 ou a extensão é anterior à 0.3.0. Atualize o Ponte (e a extensão, se veio da pasta) e reinicie o navegador. |
| *"A importação foi feita, mas a nota não foi salva…"* | O documento foi importado; só a nota falhou. Escreva-a na ficha, em **Notas e minutas**. A prioridade, se também falhou, se escolhe na ficha. |
| O botão **Guardar no Ponte** não aparece no WhatsApp Web | Ele fica no canto inferior esquerdo da página, por cima do rodapé da lista de conversas (na extensão 0.4.0 é menor e diz só **Ponte**). Se não estiver lá, o recurso não foi ligado (ícone da extensão ▸ **Usar no WhatsApp Web**) ou a página precisa ser recarregada (F5). Exige a extensão 0.4.0 ou mais nova. |
| *"O Ponte não reconheceu esta página do WhatsApp Web"* | O WhatsApp pode ter mudado a página. Use **Colar mensagens copiadas**, no painel, ou **Novo ▸ Registro manual… ▸ Colar conversa do WhatsApp**, no Ponte. |
| *"Atualize o Ponte para guardar conversas do WhatsApp"* | O Ponte instalado é anterior à 0.32. Instale a versão mais recente e reinicie o navegador. |
| *"Esta conversa já foi guardada antes e está na Lixeira…"* | Restaure-a em Ajustes ▸ Lixeira. |
| *"O recurso … já está reservado (ou em uso) por … até …"* | Não é erro: o horário escolhido está ocupado. Escolha outro horário ou outro recurso, ou espere a devolução. Em **Ocupação do dia**, na ficha da reserva, aparecem os horários já tomados. |
| O Ponte diz que o arquivo de sincronização ou o acervo é de uma versão mais nova | Outro computador ou o celular já está na versão nova. Instale a versão mais recente do Ponte neste computador (e a do Ponte de bolso). Nada se perdeu. |
| Dois botões "Importar" na página | Há duas extensões, a da pasta e a da loja. Remova a da pasta em `chrome://extensions`. |

### 11.2 IA

| Mensagem | O que fazer |
|---|---|
| *"Não foi possível conectar à IA"* | O Ollama não está aberto, ou o endereço em Ajustes ▸ Inteligência artificial está errado. |
| *"O modelo “X” não está instalado neste servidor"* | Em Ajustes ▸ Inteligência artificial, **Listar modelos do servidor** e escolha um, ou instale com `ollama pull X`. |
| *"O nome de modelo “X” não é aceito pelo Ollama"* | Escolha o modelo pela lista, em vez de digitar. |
| *"O documento, com as notas e as fontes, não coube na janela do modelo"* | Analise sem as fontes extras, use um modelo com janela maior ou escolha outro provedor. |
| *"O computador não tem memória livre para este modelo"* | Feche outros programas, use um modelo menor ou outro provedor. |
| *"A IA excedeu o tempo limite de 120 segundos"* / *"A IA demorou mais que o limite de espera (N segundos)"* | O modelo é lento para este computador ou o servidor está sobrecarregado. A análise faz mais de uma chamada. Tente de novo, use um modelo menor ou verifique o servidor de IA. |
| *"Na fila: …"* depois de clicar em **Analisar** | Não é erro: outro trabalho de IA está em andamento, e o seu começa quando ele terminar. **Tirar da fila**, na barra inferior, desiste. |
| *"Este documento não está mais no acervo"* | O documento foi apagado de vez ou saiu numa sincronização. A lista foi atualizada. Se disser que está na Lixeira, **Abrir a Lixeira** e restaure-o. |
| *"O computador principal está numa versão anterior do Ponte, que ainda não guarda as propostas da IA"* | Atualize o Ponte no computador principal e tente de novo. |
| *"A cota do seu plano ChatGPT para o Ponte acabou por enquanto"* | Veja o saldo em ChatGPT ▸ Configurações ▸ Uso. Use uma redefinição, espere a renovação ou troque de provedor. |
| *"Entre com a sua conta do ChatGPT em Ajustes ▸ Inteligência artificial"* | A sessão expirou ou foi encerrada. Entre de novo. |

### 11.3 Equipe e pasta compartilhada

| Sintoma | O que fazer |
|---|---|
| Colega não consegue conectar ao principal | O principal precisa estar com o Ponte aberto e *disponível*; os dois na mesma rede; porta 7878 liberada no firewall do principal; código de conexão atual (gerar nova chave invalida os códigos antigos). |
| *"Conflito de edição simultânea"* ao salvar | O item foi salvo em outro lugar depois que você o abriu: por outra pessoa ou, quando a mensagem diz "com o seu nome", por você mesmo em outro computador, no celular ou em outra tela. Na tarefa, use **Juntar as duas versões** ou **Ficar com a versão de lá**; nos outros itens, copie o que escreveu, descarte, abra o item de novo e aplique sua alteração. |
| *"Senha de sincronização incorreta"* | A senha não é a usada para criar o arquivo da pasta. Sem ela o arquivo não abre. |
| *"A pasta ainda não recebeu a versão mais recente"* | Espere o Google Drive ou o OneDrive terminar de sincronizar e tente de novo. |
| `● pasta fora de alcance` | A pasta não está acessível (nuvem parada, pendrive ausente). O Ponte segue com o acervo local e envia depois. |
| *"O computador principal voltou a uma cópia mais antiga do acervo…"* ou *"O acervo do computador principal foi trocado por outro…"*, com **Substituir o acervo deste computador e sincronizar** | O principal foi restaurado de uma cópia de segurança. Não é erro, e nada foi enviado nem trocado: veja [8.5](#85-quando-a-sincronização-pede-confirmação-ou-deixa-algo-de-lado) antes de confirmar. |
| *"Este computador ainda não sincronizou com esta pasta e tem N documentos no acervo…"* | Primeira sincronização com a pasta, num computador que já tem documentos: o acervo daqui será substituído pelo da pasta. O Ponte guarda uma cópia conferida do acervo daqui antes de substituir; confirme se é isso mesmo ([10.3](#103-backup)). |
| *"A cópia de … tinha alterações que não puderam ser reaplicadas; ela foi guardada em …-divergente-….ponte"* | Nada se perdeu: é a cópia de segurança de uma pasta que ia ser regravada ([8.5](#85-quando-a-sincronização-pede-confirmação-ou-deixa-algo-de-lado)). |
| *O arquivo da pasta está com … de 512 MB…* ou *O acervo passa de 512 MB e não cabe no arquivo de sincronização* (o arquivo da pasta está grande) | O arquivo da pasta tem limite de 512 MB. A partir de 70% o Ponte avisa; acima do limite, não grava nada. Esvazie a Lixeira (Ajustes ▸ Lixeira) e remova os anexos grandes que não precisam ir para os outros aparelhos; depois sincronize de novo ([8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)). |
| Apareceu `ponte-sync (1).ponte`, `ponte-sync (cópia em conflito…).ponte` ou `ponte-sync-NOME-DO-COMPUTADOR.ponte` na pasta | Foi a nuvem que criou, porque dois aparelhos gravaram ao mesmo tempo. O Ponte não a usa nem a junta, e ela pode ter alterações que não chegaram ao acervo: não apague já. Sincronize também nos outros aparelhos, confira se nada faltou e só então apague ([8.7](#87-tamanho-do-arquivo-cópias-criadas-pela-nuvem-e-o-que-não-sincroniza)). O celular não avisa dessas cópias. |
| `⚠ N pasta(s) não regravada(s)` no resumo, ou *"… não foi regravada, para não perder o que só ela tem"* | A pasta ficou como estava (sem espaço, somente leitura, nuvem travada). Resolva o motivo que a mensagem mostra e sincronize de novo; as alterações seguem guardadas neste computador. |

### 11.4 Dados

| Mensagem | O que fazer |
|---|---|
| *"Não foi possível proteger/abrir os dados deste perfil Windows"* | O acervo pertence a outra conta do Windows. Entre com a conta que fez a instalação. Se essa conta não existe mais, só uma cópia portátil (com a senha) abre em outra conta ([10.3](#103-backup)). |
| *"Sem espaço"* ao fazer uma cópia | O disco não tem espaço para a cópia e para a reserva do acervo. Libere espaço e tente de novo; nenhuma cópia foi feita. |
| A cópia automática ficou "guardada, mas não conta como boa" | Algum item do acervo não pôde ser aberto com a sua conta ou não está no formato esperado; o cartão em **Ajustes ▸ Cópia de segurança e exportação** diz qual. Enquanto ele não for corrigido (levado para a Lixeira e excluído, ou restaurado de uma cópia boa), as cópias novas também não contam, e nenhuma cópia antiga é apagada ([10.3](#103-backup)). |
| A pasta da exportação aberta tem `EXPORTACAO-INCOMPLETA.txt`, ou o `LEIA-ME.txt` traz **AVISOS** | Com `EXPORTACAO-INCOMPLETA.txt`, a exportação foi cancelada ou falhou: não use o que está na pasta; apague-a e exporte de novo numa pasta vazia e curta (por exemplo `C:\Exportacao`). Se só há AVISOS, cada um diz o que não pôde ser gravado ([10.5](#105-exportar-dados-csv)). |
| O Ponte não abre | No Prompt de Comando, `ponteproj.exe --restaurar-copia "caminho da cópia.sqlite3"` monta um acervo de recuperação a partir de uma cópia ([10.3](#103-backup)). |
| *"Item na lixeira; restaure antes de editar"* | O item foi excluído. Restaure-o em Ajustes ▸ Lixeira. |
| O aviso diário de prazos não aparece | Confira em **Ajustes ▸ Lembretes** se está ligado e se o horário já passou; o Ponte precisa estar aberto ou minimizado, e só avisa quando algo vence. Use **Mostrar um aviso de teste** e, se nem ele aparecer, veja *Configurações do Windows ▸ Sistema ▸ Notificações*. |
| Em Tarefas, uma ação em lote deixou tarefas de fora | Não é erro: a linha de resultado diz quais e por quê ([6.5](#65-ações-em-lote)). **Desfazer** vale por 30 segundos; tarefas excluídas estão em Ajustes ▸ Lixeira. |
| O aviso de uma tarefa não apareceu | Confira **Ativar resumo diário e avisos das tarefas**, os avisos marcados e o início ou prazo. Avisos perdidos aparecem em **Hoje ▸ Avisos agendados**, com os limites descritos em [6.6](#66-lembretes-de-prazos); tarefas concluídas não avisam. No celular, confira a permissão de notificações. |
| Entradas ausentes ao conferir um `.ics` | Abra **Não importadas (N)** para ver os motivos e confira **Detalhes da importação: …** para dados descartados ([6.9](#69-calendário-ics)). |
| *"Neste computador (conectado ao principal) não é possível criar várias ocorrências de uma vez"* | A repetição não funciona em computador conectado a um principal. Faça-a no computador principal ([6.8](#68-planejar-o-trabalho)). |

---

## 12. Perguntas frequentes

**O Ponte altera alguma coisa no SIGADOC?**
Não. Ele só lê a página que você abriu. Assinar, tramitar e despachar continuam no SIGADOC.

**Preciso de internet?**
Só para acessar o SIGADOC e, se quiser, para a IA em nuvem, a pasta compartilhada ou **Verificar se há versão nova** (só quando você clica; veja [10.6](#106-o-que-sai-do-computador)). O aplicativo em si funciona sem internet.

**Posso usar em dois computadores?**
Sim, pelo modo pasta compartilhada ([8.2](#82-uma-pessoa-dois-computadores-pasta-compartilhada)). Copiar o arquivo do acervo de um para o outro não funciona.

**Como levo o acervo para um computador novo?**
Pelo modo pasta compartilhada ou pela equipe ([seção 8](#8-mais-de-um-computador-equipe-e-pasta-compartilhada)), ou com a **cópia portátil**: no computador antigo, **Ajustes ▸ Cópia de segurança e exportação ▸ Exportar cópia portátil…**, com uma senha que você anota; no novo, instale o Ponte e use **Importar cópia portátil…** ([10.3](#103-backup)). A cópia portátil não leva a chave da IA, as contas de e-mail, a configuração de sincronização, os lembretes e a aparência; configure-os de novo.

**Quero ler meus dados fora do Ponte. Como faço?**
**Ajustes ▸ Cópia de segurança e exportação ▸ Exportar tudo em pasta aberta…**, numa pasta vazia, grava o acervo em arquivos comuns (um Markdown por documento, os PDFs e anexos, e um `acervo.json`). Atenção: essa pasta **não é criptografada** ([10.5](#105-exportar-dados-csv)). Para uma cópia protegida por senha, use a cópia portátil.

**Perdi meu perfil do Windows (ou reinstalei o Windows). Perdi o acervo?**
As cópias de segurança comuns só abrem na conta do Windows que as criou, então um perfil perdido as deixa sem uso. Só uma **cópia portátil** (com a senha) ou a pasta compartilhada, a equipe ou o computador principal permitem recuperar o acervo. Por isso vale exportar uma cópia portátil de vez em quando e guardá-la fora do computador, com a senha anotada em outro lugar.

**Posso restaurar uma cópia de segurança?**
Sim. **Ajustes ▸ Cópia de segurança e exportação ▸ Restaurar cópia…** monta um acervo de recuperação numa janela separada, só para olhar, sem mexer no acervo em uso. Se for o que você quer, **Usar este acervo neste computador…**; o acervo anterior fica guardado em **Acervos deste computador** ([10.3](#103-backup)).

**Posso instalar o Ponte dentro do Google Drive para usar em vários computadores?**
Não. O acervo é cifrado pela conta do Windows de cada máquina, e um banco de dados em pasta sincronizada se corrompe. Use a pasta compartilhada.

**O que acontece se eu importar o mesmo documento duas vezes?**
Se nada mudou, nada é gravado e a extensão avisa. Se mudou, o Ponte guarda uma nova versão e mantém as anteriores.

**A IA lê meus documentos sem eu pedir?**
Não. Nada é enviado à IA ao importar. O envio acontece só quando você clica em **Analisar** (ou **Analisar de novo**) ou em **Gerar com IA**, **Completar** ou **Revisar**, e, com um provedor externo, depois de você confirmar o que sai.

**A IA cria tarefas, atendimentos e reservas sozinha?**
Não. Ela propõe, o programa confere os trechos, e cada formulário abre preenchido e **não salvo**: nada é criado antes do seu **Salvar**. A IA nunca escolhe o responsável.

**Qual a diferença entre a extensão da loja e a da pasta?**
São a mesma extensão. A da loja se atualiza sozinha e não exige o modo do desenvolvedor; a da pasta vem junto com o instalador, para quem não tem acesso à loja. Use só uma das duas.

**Excluí um documento sem querer. E agora?**
Ajustes ▸ Lixeira ▸ **Restaurar**. Por padrão a Lixeira nunca é esvaziada.

**Esqueci a senha da pasta compartilhada.**
O arquivo da pasta não pode ser aberto sem ela. O acervo de cada computador continua intacto: escolha uma pasta nova, crie outra senha e sincronize de novo a partir do computador mais atualizado.

**Onde vejo a versão instalada?**
Em **Ajustes ▸ Sobre o Ponte**, ou no ícone da extensão. Lá também está **Verificar se há versão nova**.

---

## 13. Para desenvolvedores

Quem vai mexer no código encontra tudo em [`CONTRIBUINDO.md`](CONTRIBUINDO.md): a arquitetura, o mapa dos módulos de `src/`, as decisões de projeto, os formatos do acervo, como compilar e testar (`scripts/build.ps1`, `cargo test --lib`, os testes da extensão e do Android), a linha de comando, o celular e como publicar uma versão.

Cinco comandos do `ponteproj.exe` valem a pena conhecer:

- `ponteproj.exe --import-plan arquivo.json [--dry-run] [--saida resultado.json]` cria, de uma vez, um registro (ou usa um documento existente pelo número, ou nenhum) com várias tarefas ligadas, e os projetos e categorias que o plano lista e ainda não existem, a partir de um arquivo JSON; o registro novo e as tarefas podem levar anexos (`attachments`, caminho relativo à pasta do plano), conferidos antes de gravar e nunca anexados duas vezes. Repetir o mesmo arquivo no mesmo computador não duplica nada e termina o que uma interrupção tenha deixado por fazer. O formato e os limites estão em [`CONTRIBUINDO.md`](CONTRIBUINDO.md), seção 7.
- `ponteproj.exe --export-state [--pedido UUID | --documento NUMERO | --projeto NOME | --busca TERMO] [--com-texto] --saida estado.json` grava num arquivo novo os registros e as tarefas encontrados, cada um com uma referência que é a mesma em todos os aparelhos, a versão, a situação (presente ou na Lixeira) e um resumo SHA-256 do conteúdo, que diz se ele mudou depois da leitura. Só lê o acervo e funciona com o Ponte aberto. O arquivo traz conteúdo do acervo em claro: apague-o quando não precisar mais dele.
- `ponteproj.exe --revise-plan revisao.json [--dry-run] [--saida resultado.json]` corrige o que já foi postado: o título, o texto, a origem e a data de um registro manual, os campos das tarefas, a conclusão e a reabertura, e manda registro ou tarefa para a Lixeira (nunca apaga de vez); também cria tarefas novas no registro e anexa arquivos ao registro e às tarefas que já existem (um arquivo com o mesmo nome e o mesmo conteúdo já anexado sai como `existing`; o mesmo nome com outro conteúdo é recusado). Cada item é indicado pela identidade e pela versão que o `--export-state` deu, e cada mudança é conferida e gravada sozinha: a que encontra o item alterado depois da leitura (uma tarefa concluída no celular, por exemplo) é recusada com "alterado depois da leitura; leia de novo", e as outras entram. Só registro manual é editado; repetir a mesma revisão devolve o resultado gravado. Detalhes em [`CONTRIBUINDO.md`](CONTRIBUINDO.md), seção 7.
- `ponteproj.exe --sync --saida sincronizacao.json` faz, sem abrir a janela, a sincronização com a pasta compartilhada, quando a senha está guardada neste computador, e grava o mesmo resumo da tela (pastas gravadas e fora de alcance, conflitos, cópias guardadas à parte). Com o Ponte aberto, ele não faz nada e pede para fechar o Ponte ou usar **Sincronizar** na janela; ele termina em até 15 minutos; ele nunca substitui o acervo, e se a sincronização pedir uma decisão sua, diz que é preciso abrir o Ponte. Detalhes em [`CONTRIBUINDO.md`](CONTRIBUINDO.md), seção 7.
- `ponteproj.exe --restaurar-copia "caminho da cópia.sqlite3"` monta um acervo de recuperação a partir de uma cópia, mesmo quando o Ponte não abre ([10.3](#103-backup)).

O que o repositório contém: o aplicativo (`src/`, `Cargo.*`), a extensão (`extension/`), o celular (`mobile/`), o instalador e os scripts (`installer/`, `scripts/`), os testes (`tests/`) e os documentos [`README.md`](README.md), [`GUIA_DO_USUARIO.md`](GUIA_DO_USUARIO.md), [`CONTRIBUINDO.md`](CONTRIBUINDO.md) e [`mobile/README.md`](mobile/README.md). Os instaladores e as notas de cada versão estão nas [Releases](https://github.com/demusis/ponteproj/releases).

---

## 14. Autoria e licença

O Ponte foi concebido e desenvolvido por **Carlo Ralph De Musis** e **João Gabriel Bezerra Estrela**. No programa, **Ajustes ▸ Sobre o Ponte** mostra estes créditos, a versão e o endereço do projeto.

O código é distribuído sob a licença **MIT** (arquivo [`LICENSE`](LICENSE)): pode ser usado, copiado, modificado e redistribuído livremente, inclusive para fins comerciais, desde que o aviso de autoria e a licença sejam mantidos. O software é fornecido sem garantias.

O Ponte não é um produto do SIGADOC nem da sua mantenedora; ele apenas lê, no navegador da pessoa, as páginas às quais ela já tem acesso. Assinaturas, tramitação e a versão oficial dos documentos continuam no SIGADOC.
