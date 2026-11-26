# Ponte — Para quem vai mexer no código

Este arquivo reúne o que antes era a seção "Para desenvolvedores" do [`README.md`](README.md): como o programa se divide, onde cada coisa mora, como compilar, testar e publicar. O que a pessoa usuária precisa saber está no [`README.md`](README.md) e no [`GUIA_DO_USUARIO.md`](GUIA_DO_USUARIO.md); o aplicativo de celular tem o [`mobile/README.md`](mobile/README.md).

## Sumário

1. [Arquitetura em uma olhada](#1-arquitetura-em-uma-olhada)
2. [Mapa dos módulos](#2-mapa-dos-módulos)
3. [Decisões que vale conhecer](#3-decisões-que-vale-conhecer)
4. [Formatos do acervo e da pasta compartilhada](#4-formatos-do-acervo-e-da-pasta-compartilhada)
5. [Compilar e testar](#5-compilar-e-testar)
6. [Registrar o host para um binário de desenvolvimento](#6-registrar-o-host-para-um-binário-de-desenvolvimento)
7. [Linha de comando e variáveis de ambiente](#7-linha-de-comando-e-variáveis-de-ambiente)
8. [Ponte de bolso (Android)](#8-ponte-de-bolso-android)
9. [Publicar uma versão](#9-publicar-uma-versão)
10. [O que está no repositório](#10-o-que-está-no-repositório)

---

## 1. Arquitetura em uma olhada

```
Chrome/Edge ──(Native Messaging)──► ponteproj.exe (host nativo) ──► acervo.sqlite3 (DPAPI)
   extension/                            src/native.rs                  src/storage.rs
                                              │
   ponteproj.exe (egui) ◄── src/app.rs ───────┘
        │
        ├── Equipe e sincronização: HTTP/JSON na intranet, fila offline, conflitos (src/intranet.rs)
        ├── Pasta compartilhada: arquivo ponte-sync.ponte cifrado (src/sharedfolder.rs)
        └── IA: Ollama (src/ai.rs) ou ChatGPT por assinatura (src/chatgpt.rs)
```

O mesmo executável faz os dois papéis. Aberto pelo usuário, mostra a janela. Aberto pelo navegador, com a origem `chrome-extension://<id>/` como argumento, atende a extensão pela entrada e saída padrão e termina.

O crate tem a *feature* `desktop` (padrão), que traz a janela, o leitor de PDF e todas as telas. Sem ela (`--no-default-features`), a biblioteca guarda só o núcleo: acervo, cifragem, sincronização, e-mail e modelos. É esse núcleo que roda no celular (`mobile/rust`). A *feature* `shots` é só de desenvolvimento: `ponteproj --shots PASTA` abre a janela sobre um acervo de exemplo e salva uma imagem de cada tela; nunca faz parte de uma versão publicada.

## 2. Mapa dos módulos

Uma linha por módulo de `src/`, a partir do comentário de abertura de cada arquivo. Os módulos marcados com ¹ só existem com a *feature* `desktop`.

### Núcleo (também compilado para o celular)

| Módulo | Papel |
|---|---|
| `lib.rs` | A biblioteca com todos os módulos |
| `main.rs` | Decide se abre a janela, atende o navegador ou executa uma opção de linha de comando |
| `storage.rs` | O acervo: esquema SQLite, migrações, proteções de gravação e a API de documentos; `Store` é a única porta de entrada |
| `protection.rs` | Cifra com a DPAPI da conta do Windows; o banco nunca recebe JSON de documento em claro |
| `paths.rs` | Onde fica o acervo: `PONTEPROJ_DATA_DIR`, ou o acervo que o ponteiro `acervo-em-uso.json` de `%LOCALAPPDATA%\PonteProj` indica, ou essa própria pasta |
| `auto_backup.rs` | Cópia automática do dia e "Fazer cópia agora" (motor conferido de `upgrade_backup`), manifesto e retenção só do que o manifesto registra |
| `recovery.rs` | "Restaurar cópia…" e `--restaurar-copia`: acervo de recuperação numa pasta própria, desligado da sincronização, e a troca do acervo em uso pelo ponteiro |
| `portable_copy.rs` | Cópia portátil `.pontecopia` (com senha): exportação sem substituir arquivo e importação num acervo de recuperação limpo |
| `model.rs` | O que a extensão envia (`Capture`), validação, limites e tipos de resumo e detalhe |
| `native.rs` | Host do Native Messaging: quadros JSON com tamanho, IDs de extensão aceitos, respostas que sempre explicam a recusa |
| `files.rs` | PDFs importados junto com uma captura: limites, guarda cifrada e exportação |
| `attachments.rs` | Anexos de documentos, tarefas e atendimentos (guardados cifrados; passam pela Lixeira) |
| `dossier.rs` | Vínculos entre documentos e histórico imutável de versões importadas; detecção de juntada |
| `manual.rs` | Registros manuais: documentos criados no Ponte (ligação, memorando, papel, e-mail) |
| `record_import.rs` | Um registro criado junto com seus anexos, tudo ou nada |
| `whatsapp.rs` | Leitor do texto copiado de uma conversa do WhatsApp e o que o registro desse tipo guarda |
| `mail.rs` | E-mails `.eml` importados como registro manual (decodificador MIME próprio) |
| `imap.rs` | Leitura da caixa de e-mail por IMAP sobre TLS, só leitura |
| `tasks.rs` | Tarefas: modelo, validação, dependências e a cascata que conclui as tarefas dos juntados |
| `projection.rs` | Projeção em dias úteis a partir das dependências das tarefas; nunca gravada |
| `risk.rs` | Entregas em risco: tarefas abertas com prazo que o plano ou a projeção não cumpre; nunca gravado |
| `impact.rs` | Efeito de uma mudança de planejamento ainda não salva ("Efeito desta mudança"); nunca gravado |
| `holidays.rs` | Dias sem expediente: feriados nacionais, os do estado escolhido e os dias cadastrados |
| `library_settings.rs` | Configurações da biblioteca: textos pequenos que pertencem ao acervo e sincronizam com ele (hoje, os feriados) |
| `recurrence.rs` | Repetição de tarefas e de usos de recursos: calcula datas e monta cópias em memória, sem gravar |
| `categories.rs` | Categorias de tarefas e documentos (lista única, compartilhada na equipe) |
| `projects.rs` | Projetos: agrupamento opcional de tarefas, com progresso, risco e linha do tempo calculados na hora |
| `resources.rs` | Recursos (salas, livros, equipamentos), usos, e a regra de choque de horário |
| `saiop.rs` | Atendimentos (controle do gabinete) e o importador `.xlsx` da aba `PROCESSOS` |
| `trash.rs` | Lixeira: exclusão reversível, restauração e limpeza por prazo |
| `calendar_ics.rs` | Exportação iCalendar e importação conferida e parcial |
| `export.rs` | Exportação em CSV (documentos, tarefas, atendimentos, recursos, usos de recursos e projetos) |
| `intranet.rs` | Modos de rede, sincronização, fila offline, mesclagem em três vias, conflitos e a confirmação de substituição do acervo |
| `idmap.rs` | Tradução dos números de itens entre acervos (itens criados sem conexão) |
| `sharedfolder.rs` | Arquivo de transporte da pasta compartilhada (PBKDF2 + AES-256-GCM) e a guarda de cópias divergentes |
| `ai.rs` | A IA opcional: configuração, API do Ollama, conferência e reparo de cada resposta |
| `chatgpt.rs` | "Entrar com o ChatGPT": uso do plano da própria pessoa |
| `ai_roles.rs` | As duas etapas da análise (Extrator e Propositor) e o programa que as junta |
| `ai_eval.rs` | A régua: documentos fictícios com o resultado esperado (`ai_casos.json`, `ai_minutas.json`) |
| `evidence.rs` | Fontes para a IA e conferência literal de trechos |
| `prompting.rs` | Montagem do pedido à IA em camadas, detecção de conflito entre instruções |
| `draft_check.rs` | Conferência automática da minuta: código puro, sem IA |
| `draft_tools.rs` | Exportação da minuta em RTF e comparação de versões |
| `work_context.rs` | Contexto de trabalho de cada documento (finalidade, remetente, prioridade, fontes extras) |
| `work_templates.rs` | Modelos de trabalho: versões, instruções, exemplos, referências e registro de geração |
| `template_bundle.rs` | Exportação e importação de modelos e instruções em JSON versionado |
| `extraction.rs` | Texto dos arquivos anexados a exemplos de modelo |
| `suggestion.rs` | Sugestão lexical de modelo e de exemplos (TF-IDF) |
| `netdiag.rs` | Como o programa chega à internet: certificados, proxy, falhas e teste de conexão |
| `update_check.rs` | "Verificar se há versão nova": consulta ao GitHub só a pedido |
| `ficha_export.rs` | A ficha de um documento como uma página `.html` única |
| `pdf_reader.rs` | Leitura de PDF e OCR nativos do Windows, em memória |
| `guide.rs` | O guia do usuário: `GUIA_DO_USUARIO.md` embutido e convertido em página |
| `labels.rs` | Rótulos e formatos mostrados à pessoa; valores internos nunca chegam à tela sem passar por aqui |

### Janela ¹

| Módulo | Papel |
|---|---|
| `app.rs` | A janela principal: áreas, barra lateral, atalhos, barra inferior |
| `app/today.rs` | Área **Hoje** |
| `app/week.rs` | Visão **Semana** de Hoje |
| `app/calendar.rs` | Grade do mês compartilhada por Hoje e Recursos |
| `app/calendar_exchange.rs` | Exportar e conferir `.ics` na tela |
| `app/library.rs` | Lista de documentos e tela inicial |
| `app/ficha.rs` | A ficha do documento e os cartões de cada aba |
| `app/minuta.rs` | Aba de minutas e janelas de revisão do que a IA propõe |
| `app/conference.rs` | Painel **Conferência da minuta** |
| `app/proposals.rs` | Bloco **Propostas** da análise e janela **Material utilizado** |
| `app/queue.rs` | Confirmação de envio, fila de trabalhos de IA e avisos de documento que saiu do acervo |
| `app/search.rs` | Busca em todo o acervo (Ctrl+K) e **Ações** |
| `app/repetition.rs` | Repetição finita, com prévia fixa até gravar |
| `app/projects.rs` | Área **Projetos**; `app/projects/chart.rs` desenha a linha do tempo |
| `app/settings.rs` | Ajustes: seções, configuração de IA, login do ChatGPT, feriados |
| `app/windows.rs` | Janelas e diálogos secundários |
| `app/tour.rs` | Só desenvolvimento: o roteiro de telas de `--shots` |
| `tasks_ui.rs` | Painel **Tarefas**: visões, formulário, dependências, ações em lote |
| `project_ui.rs` | O projeto nas telas de tarefas: etiqueta, lista do formulário e filtro |
| `category_ui.rs` | Categorias nas telas: etiquetas, seletor, filtro e gerenciador |
| `templates_ui.rs` | Área **Modelos** |
| `resources_ui.rs` | Área **Recursos** |
| `mail_ui.rs` | Contas, pasta, filtro e lista de mensagens de e-mail |
| `doc_picker.rs` | Escolher um documento do acervo por busca |
| `reminders.rs` | Aviso diário de prazos e avisos de cada tarefa |
| `windows_ui.rs` | Seletor de arquivos e verificação do registro do host (Win32) |
| `single_instance.rs` | Uma janela por acervo: o segundo início entrega o pedido à janela aberta; toda janela marca presença (`janelas.lock`) e `--sync` segura o lugar das janelas enquanto roda |
| `state_export.rs` | `--export-state`: registros e tarefas com identidade, versão e resumo do conteúdo, só leitura |
| `plan_revision.rs` | `--revise-plan`: muda o que existe (registro manual e tarefas), pela identidade, cada mudança conferida e gravada sozinha pela função da tela, com recibo |
| `cli_sync.rs` | `--sync`: a troca com a pasta compartilhada sem a janela |
| `cli_output.rs` | O arquivo `--saida` de `--export-state`, `--sync` e `--revise-plan`: novo e só da conta que executa |
| `content_digest.rs` | Conteúdo comparável (o de `edit_check`, entre processos) de registro e tarefa e o SHA-256 dele |
| `help_ui.rs` | O ícone ⓘ de ajuda |
| `theme.rs` | Cores, fontes, tamanhos, espaçamentos e ícones, num lugar só |
| `widgets.rs` | Peças de que toda tela é feita: botões, cartões, abas, etiquetas, aviso flutuante |
| `icon.rs` | Ícone da janela, do executável e da extensão |

Também em `src/`: `ai_casos.json`, `ai_minutas.json` e `whatsapp_vetores.json` (dados dos testes e da régua), `shots.rs` e `shots_data.rs` (só desenvolvimento) e `projects/store_tests.rs` (testes dos projetos no acervo). Fora de `src/`:

| Pasta ou arquivo | Papel |
|---|---|
| `extension/` | Extensão MV3: `capture-core.js` (leitura da página e validação), `content.js` (painel), `history.js` (tramitação), `files.js` e `background.js` (PDFs e host nativo), `popup.*` (inclui as importações recentes e **Usar no WhatsApp Web**), `whatsapp-core.js` e `whatsapp.js` (recurso opcional do WhatsApp Web) |
| `mobile/rust/` | Núcleo do celular: usa a biblioteca do Ponte sem a janela e a expõe por JNI (`libponte_mobile.so`) |
| `mobile/android/` | O aplicativo Android (Kotlin, Jetpack Compose) |
| `installer/Ponte.iss` | Instalador Inno Setup |
| `scripts/` | `build.ps1`, `build-installer.ps1`, `build-webstore-package.ps1`, `install-app.ps1`, `install-native-host.ps1` |
| `tests/` | Fluxo nativo (`native_flow.rs`), extensão (`node --test`, Playwright) e fixtures fictícias |
| `.github/workflows/verificacao.yml` | A verificação a cada envio: formatação, clippy, testes do aplicativo e da extensão |

## 3. Decisões que vale conhecer

- **Identidade de um documento** é o número oficial validado por expressão regular, nunca um ID de página.
- **Tudo o que vai para o SQLite passa por `protection::seal`.** Colunas indexadas guardam resumos criptográficos, nunca o valor: os testes de cifragem procuram números e textos em claro no arquivo do acervo.
- **Capturas são imutáveis.** Conteúdo novo cria versão; conteúdo idêntico é ignorado com aviso, sem gravar nada.
- **Dois IDs de extensão são aceitos:** o da pasta instalada (`extension-id.txt`) e o da Chrome Web Store (`extension-store-id.txt`). O instalador autoriza os dois no navegador e o executável confere os dois.
- **O host nunca fecha calado.** Origem desconhecida ou acervo que não abre são respondidos com `{ok:false,error:{code,message}}`, que a extensão mostra. Os `extras` da importação (nota e prioridade) são conferidos antes de importar e aplicados depois (`apply_extras`): a falha em gravar nunca desfaz a importação. `import_record` recebe uma conversa do WhatsApp Web com até 10 arquivos, confere tudo antes de gravar e responde `imported` ou `already`.
- **Mutações de equipe** (`IntranetMutation`) são a única forma de alterar o acervo em rede; a fila offline e a pasta compartilhada reaplicam as mesmas mutações. Cada alteração enviada ao computador principal leva um identificador desde o primeiro envio, e o principal reconhece o reenvio sem aplicar duas vezes.
- **Substituir o acervo exige confirmação.** Quando a história do computador principal rompe com a da cópia local (revisão menor, ou outro acervo), o cliente não envia a fila e não substitui nada: devolve a mensagem marcada com `[confirmar-substituicao]`. Com o "sim" da pessoa, uma cópia verificada do acervo é guardada antes, em `copias-antes-da-substituicao`, ao lado do arquivo do acervo, nomeada pelo estado dele (o mesmo estado reaproveita a cópia).
- **Pasta compartilhada: nada se perde por uma regravação.** Uma cópia com alterações que não puderam ser reaplicadas é guardada ao lado, como `ponte-sync-divergente-<hash>.ponte`, antes de ser regravada; se isso não for possível, a pasta fica como está e o resumo diz *⚠ N pasta(s) não regravada(s)*. O acervo de cada computador tem ainda a última cópia gravada (`acervo.sqlite3-guarda.ponte`).
- **Modelos de trabalho** usam as tabelas `work_templates`, `work_template_versions`, `instruction_blocks`, `instruction_block_versions`, `template_examples` e `draft_generations`. Os itens são endereçados por `uid` (UUID), não pelo número da linha, o que dispensa tradução de números na sincronização; só o registro de geração, que aponta para documento e captura, passa por `idmap`. A camada confiável do prompt só recebe texto de modelo, instruções e pedido; documentos e exemplos vão como dados.
- **A conferência dos critérios da minuta é um cache local** (`draft_conferences`): recalculável, fora da sincronização e sem mudar o formato.
- **Configurações da biblioteca** (`library_settings`) são textos pequenos com nome, sincronizados em todos os modos; hoje guardam os feriados (chave `holidays`). Se dois aparelhos mudam ao mesmo tempo, vale a mudança aplicada por último.
- **Limites:** 500 KiB de texto e 1 MiB por pacote de captura, até 10 PDFs, 8 MiB por PDF e 16 MiB de PDFs por importação, 8 MiB por anexo e 20 anexos por item, 500 mensagens por conversa do WhatsApp, 100 MiB por planilha `.xlsx` (256 MiB descompactada).
- **A extensão só atua em `https://www.sigadoc.mt.gov.br`** e remove segredos de URL. A única exceção é o recurso opcional do WhatsApp Web (`https://web.whatsapp.com`), que fica desligado até a pessoa ligá-lo e só então pede a permissão ao navegador.
- **O acervo em uso é escolhido por um ponteiro, nunca por troca de arquivos.** `%LOCALAPPDATA%\PonteProj\acervo-em-uso.json` (`{"versao":1,"pasta":"…"}`, gravado inteiro por `atomic_file`) diz qual pasta de dados o Ponte abre; sem ele, abre a própria `PonteProj`. Toda entrada que abre o acervo passa por `paths::resolution()` (lida uma vez por processo: uma janela fica no acervo em que abriu): a janela, o host nativo, `--serve`, `--import-json`, `--list`, `--import-templates`/`--export-templates`, `--copia-antes-de-atualizar`, o guia e os arquivos ao lado do acervo (exportados, temporários, lembretes, aparência). Um ponteiro ilegível, ou que aponta para uma pasta sem `acervo.sqlite3` ou para um acervo de recuperação que não terminou de ser montado, não é seguido: a janela abre o acervo principal e mostra o aviso (nunca um acervo vazio calado); quem grava sem ninguém olhando não cai para o principal: o host nativo recusa a importação (`library_unavailable`, "nada foi importado") e `--copia-antes-de-atualizar` responde `erro`, para o instalador perguntar. A janela que o host nativo abre para um documento recebe `PONTEPROJ_ACERVO_DO_PEDIDO` e só mostra aquele número no acervo que o importou. `PONTEPROJ_DATA_DIR` definida sempre vence o ponteiro. Nenhum código apaga, renomeia ou substitui os arquivos de um acervo para trocá-lo. Trocar de acervo é recusado enquanto outra janela do Ponte (em qualquer acervo deste computador, pela trava `janela.lock` ou pela presença `janelas.lock`, que também pega uma janela sem `janela.lock` e o `--sync`) ou um `--serve` (trava `servidor.lock`, sem a qual o `--serve` nem começa) estiver usando um acervo, e enquanto a própria janela tem trabalho, sincronização ou computador principal em andamento. A troca (`PonteApp::use_library`) primeiro confere, depois leva a janela pelo fechamento normal sem desligar nada (o guarda de pendências pergunta; "Voltar" deixa a janela exatamente como estava); só depois que o fechamento passou ela para a sincronização e o computador principal e espera o que já foi despachado terminar (`intranet::syncs_in_flight`/`host_requests_in_flight`, contados onde o trabalho roda, até 20 s; sem terminar, nada é gravado e o Ponte abre de novo no mesmo acervo, dizendo por quê); só então o ponteiro é gravado (`recovery::adopt`) e o Ponte abre de novo no acervo escolhido (`backup::take_relaunch`, depois de soltar a trava da janela). A própria trava só dispensa a janela que de fato a segura. Uma janela nunca continua aberta num acervo que deixou de ser o em uso. O host nativo confere de novo a escolha antes de cada pedido (`native::serve_checked`) e recusa com `library_unavailable` um pedido que chega depois de uma troca. As versões anteriores do Ponte não conhecem o ponteiro e sempre abrem o acervo principal.
- **Só o acervo em uso troca dados com outros computadores.** Uma janela num acervo que não é o em uso (aberta para olhar, ou, por defesa, uma cuja escolha mudou por fora: outro usuário, um Ponte antigo) só olha (`LibraryPlace::only_looking`): sem cópia automática, sem expirar a Lixeira, sem lembretes nem aviso de teste, sem caixa de e-mail, e sem transporte. Todo caminho que fala com um computador principal ou com uma pasta pergunta antes `Store::contact_allowed` (fora de "só olhar" e fora de uma entrada pendente), inclusive as verificações de versão (`ensure_host_schema`) e os pings de "Usar código" e "Testar conexão" (`ping_host_from`); o cartão da pasta nem lê o arquivo. Além disso: `Store::set_transport_off` faz `remote_mutate` guardar toda alteração na fila e recusa `sync_from_host`/`sync_with_folders` (`intranet::TRANSPORT_OFF`), e `IntranetPanel::set_transport_off` não inicia sincronização nem computador principal, seja qual for a configuração guardada. O papel de sincronização volta só quando o acervo passa a ser o em uso.
- **Acervo de recuperação = uma pasta de dados nova e completa**, irmã da principal (`PonteProj-recuperacao-AAAAMMDD-HHMMSS`), criada com exclusividade por quem a monta e marcada por último com `acervo-de-recuperacao.json` (sem esse arquivo, a pasta não é um acervo de recuperação; numa falha, a pasta inteira, toda da própria execução, é removida). A cópia é lida só para leitura (imutável quando não tem `-wal`), copiada pelo backup online, conferida com `quick_check`, todos os conteúdos cifrados de todas as tabelas são abertos com a conta do Windows (`recovery::verify_sealed`) e a sincronização é desligada (`recovery::SYNC_TABLES`: configuração, fila, conflitos, tradução de números, história de principal, recibos) **antes** de `Store::open`, que só então migra, e só na pasta nova; depois da migração, `recovery::verify_sealed_strict` confere pelo esquema todo valor cifrado (toda coluna BLOB que não termina em `_hash`). A montagem acontece numa pasta `….montando` com o arquivo `montagem-incompleta.txt` e só recebe o nome final, por `atomic_file::move_no_replace`, depois do marcador com `"completo": true`; `paths::ensure_openable` faz toda abertura comum (inclusive por `PONTEPROJ_DATA_DIR` e pelo ponteiro) recusar uma pasta de recuperação incompleta. A janela que mostra o acervo de recuperação recebe `PONTEPROJ_DATA_DIR` e `PONTEPROJ_JANELA_DE_RECUPERACAO=1`: tem trava e pedidos próprios, não faz cópia automática enquanto não for o acervo em uso e mostra a faixa "só para olhar".
- **Cópia portátil não é arquivo de sincronização.** O `.pontecopia` leva o mesmo conteúdo do arquivo da pasta compartilhada (o `CabinetSnapshot` e os bytes dos PDFs e anexos, `sharedfolder::pack`, PBKDF2 + AES-256-GCM com o cabeçalho autenticado), mas começa com `PONTE-COPIA1\n` (`sharedfolder::PORTABLE_MAGIC`) em vez de `PONTE-SYNC1\n`: nenhum leitor de sincronização, do computador ou do celular (que compila o mesmo `sharedfolder`), o aceita, e o deste Ponte diz o que ele é. O leitor da cópia portátil recusa um arquivo de sincronização e uma cópia `.sqlite3`. A importação lê o arquivo uma vez (até 512 MB), confere a senha e desempacota tudo **antes** de criar qualquer coisa; só então monta um acervo novo numa pasta de recuperação, aplica o retrato e segue o mesmo caminho de "Restaurar cópia…". A exportação mede o conteúdo (a soma dos tamanhos de todo valor que vai na cópia) dentro da mesma transação de leitura que exporta, antes de carregar qualquer coisa, e recusa acima de 200 MB (o pico de memória fica perto de três vezes isso); recusa também uma Lixeira com item que não pode ser lido e qualquer tarefa que não possa ser lida (inclusive dentro de documento arquivado); os recibos entram na medida. O corpo cifrado é `[u64][itens empacotados][u64][extras]`, e os extras levam os recibos das importações concluídas (`import_receipts`), para que uma repetição não traga de volta o que foi excluído de vez. O arquivo é publicado sem nunca substituir outro (`atomic_file::move_no_replace`). A senha nunca é gravada, e os campos dela são limpos (texto e histórico de desfazer) ao sair do formulário. O que não viaja está em `portable_copy::NOT_CARRIED` e no cartão.
- **Entrar numa pasta ou num computador principal com um acervo que tem qualquer coisa** (tudo o que o retrato substitui, inclusive configurações salvas como os feriados: `intranet::LIBRARY_INVENTORY`, que um teste mantém em dia com `CabinetSnapshot`) pede confirmação (`[confirmar-substituicao]`) e, com o "sim", guarda antes uma cópia verificada em `copias-antes-da-substituicao`; se essa cópia não passa na conferência da restauração, a substituição para (`[confirmar-copia-ruim]`, com o item e o lugar da cópia) e só segue com "Substituir mesmo assim" (`Store::accept_bad_safety_copy`, que só o painel do computador liga; o celular para e mostra a mensagem). Um computador que passa a ser cliente com acervo próprio fica com `join_replaces_items` (`IntranetConfig::join_pending`) até a substituição confirmada; essa marca gravada, e não a contagem, é a trava do envio, e ela sobrevive a passar por "Só neste computador" e voltar (só uma cópia do principal aplicada a desfaz): `remote_mutate` não envia nada (as alterações ficam na fila e viram conflitos depois da confirmação). Só uma semente de feriados de verdade (`seed`) na fila fica fora da contagem. Na primeira entrada de um acervo restaurado ou importado (`Store::is_recovery_library`) a substituição é pura: nada dele vai para a pasta, nem pela compatibilidade com cópias de esquema antigo.
- **Cada item tem uma identidade, dada na mesma instrução que cria a linha** (acervo 22, `src/idents.rs`). Gatilhos dão a toda linha nova de documentos, versões, notas, minutas, análises, PDFs, vínculos, tarefas, anexos, atendimentos, lotes e exemplos uma identidade aleatória em `item_ident` e a tiram com a linha; outros mantêm em `current_pointer` a nota atual (a de maior número) e a análise atual (a feita por último, como `current_analysis`) de cada documento, sem nunca gravar em `documents`. Cada conexão anota, numa tabela TEMP só dela, cada linha que insere enquanto um registro está aberto (`Store::run_logged`) com a identidade que ela recebeu naquela mesma escrita (um gatilho TEMP em `item_ident`, que só existe com o registro aberto; quem abre o registro o fecha antes de cada commit): a alteração posta na fila leva as identidades das linhas que ELA inseriu, nunca lidas de novo depois do commit (`OutboxEntry::idents`, só local), e quem a reaplica dá essas identidades às linhas que a reaplicação inseriu para as mesmas vagas (`Store::execute_carrying`); um item só encontrado (versão nova de documento conhecido) nunca recebe identidade de fora. Uma falha das identidades na troca para a sincronização antes de gravar qualquer coisa; na origem, a alteração vai para a fila mesmo sem elas. Desde a F3 (0.52.0) as identidades endereçam as alterações (ver o item **Provas das alterações**, adiante); o arquivo da pasta no formato 9 e o protocolo da equipe V2 as levam (ver o item seguinte). A passagem do 21 para o 22 acontece numa só transação sob a trava de escrita, depois de uma cópia conferida do estado exato travado (`backups/antes-do-acervo-22-<data>.sqlite3`, feita como as do instalador, com arquivo parcial exclusivo da tentativa e publicação sem substituir: `quick_check`, versão, contagem e resumo SHA-256 de todo o conteúdo iguais aos do estado travado; uma cópia anterior só é reaproveitada com essa prova, e uma medida de espaço livre que falha recusa a atualização), e reescreve as proteções de **toda** tabela; um Ponte anterior que estava com o acervo aberto continua lendo, mas não grava mais nada. Se a passagem não pode ser feita numa abertura (espaço que não se consegue medir, falta de espaço, cópia ou gravação que falha), o acervo abre como estava, no 21, com a fila intacta e um aviso (`Store::take_upgrade_notice`, mostrado pela janela e pelo celular), e a abertura seguinte tenta de novo; `--import-plan --dry-run` lê um 21 como está, sem migrar. O horário de cada análise vira microssegundos por um só conversor (`idents::analysis_micros`), usado pela leitura do produto e, como a função SQL `ponte_analysis_micros` registrada em toda conexão do Ponte, pelos gatilhos do ponteiro; um Ponte anterior não a tem, e as gravações dele que acionariam esses gatilhos são recusadas ao serem preparadas.
- **O arquivo da pasta no formato 9 leva as identidades, num arquivo de nome novo na mesma pasta** (F2b, `src/sharedfolder.rs`, `src/formatfloor.rs`, `Store::sync_with_folders`). O retrato ganha `idents` (uma tripla `["tipo",linha,"<32 hex>"]` por linha que ele de fato projeta, em ordem de tipo e linha) e `ident_epoch`; o diário, `idents` de cada alteração; nada disso aparece num arquivo 8. `idents::check` exige formato 9 ⇔ esquema 22 no cabeçalho ⇔ época não vazia, triplas em ordem estrita, tipos conhecidos, 32 dígitos hexadecimais, nenhuma identidade repetida e exatamente uma tripla por linha projetada (zero linhas, zero triplas), e roda sobre o próprio objeto que vai ser publicado, antes de tocar qualquer destino, e sobre todo 9 lido. Os arquivos são classificados pelo cabeçalho autenticado, nunca pelo nome: para cada caminho configurado P, o arquivo 9 é P quando P já é um 9 da linhagem; senão é `<nome>-formato9.ponte` ao lado (`sharedfolder::nine_path`), e P recebe a **trava**: formato 9 com `points_to`, corpo cifrado `{"moved_to":…}` (`sharedfolder::write_stub`, lida como `Found::Moved`). Um `-formato9.ponte` que existe e não é um 9 da linhagem impede a atualização com o motivo; dois itens da lista que são o mesmo arquivo (outra caixa, ou um é o 9 do outro) são recusados ao salvar e ao sincronizar. O escritor guarda o começo de cada destino lido (magia e cabeçalho, sal e nonce incluídos, `sharedfolder::header_line`) e o compara, byte a byte, logo antes de renomear; qualquer diferença para a troca sem adotar nada (`sharedfolder::ChangedMeanwhile`). O **piso** (`formatfloor`, `formato-minimo.json` na pasta do aparelho, fora de todo acervo; no celular, em `filesDir`) guarda, por linhagem, o formato mínimo já visto: sobe assim que um 9 ou uma trava da linhagem é lido (antes de qualquer outra coisa poder parar a troca) ou gravado, nunca desce, e é lido, mudado e substituído sob uma trava do sistema operacional (`formatfloor::with_lock`: abertura exclusiva no Windows, `flock` no celular; o sistema a solta quando o processo termina, e ninguém a toma por idade); toda gravação de um 8 pelo núcleo (pastas e guarda) acontece sob essa mesma trava, com o piso relido dentro dela (`Store::under_floor_lock`), e a adoção de um resultado 8 o relê também. O envio do celular ao Drive, feito pelo aplicativo depois do núcleo, só confere que o arquivo do Drive ainda é o que foi lido. A **atualização** (promoção) acontece num computador (nunca no celular nem no cliente de equipe) com identidades provisórias e piso abaixo de 9, dentro de uma troca do formato 8, quando: toda pasta configurada está acessível (Q3), nenhum `-formato9.ponte` está no caminho, as cópias lidas têm a mesma revisão e o mesmo conteúdo, a cópia de segurança é a da pasta, nenhuma tradução de números está pendente, a pasta não tem cópias em conflito da nuvem e toda a fila foi reaplicada sem recusa; senão a troca segue no 8 e o relatório traz `promotion_wait` ("Sincronize antes de atualizar o arquivo da pasta: …"). O corte é o acervo temporário da própria troca: a época é `snapshot_identity` do resultado e toda linha recebe `idents::stamped_ident` (SHA-256 de linhagem, época, tipo e linha). A publicação segue uma ordem só: (1) o 9 vai para **todos** os espelhos, cada um publicado sem substituir nada (`atomic_file::move_no_replace`: o 9 de outro promotor nunca é sobrescrito) e relido autenticado; o piso sobe no primeiro; qualquer falha para a troca sem adotar nada e a próxima continua de onde está; (2) os cartões da troca são gravados; (3) cada nome antigo recebe a trava por `sharedfolder::install_stub`: o que ele tem é COPIADO à parte (verificado) e a trava o substitui numa só troca, depois de comparar mais uma vez o começo do arquivo; o nome nunca fica vazio. Numa pasta de nuvem não existe troca atômica condicional, então um escritor antigo que ainda vença o último instante não é impedido, e sim detectado depois: para todo aparelho que já viu o 9, qualquer arquivo 8 no nome antigo é uma cópia antiga (guardada à parte, aproveitada pela regra abaixo, e a trava volta), inclusive um 8 de OUTRO acervo que uma versão anterior criou ali ao não encontrar o arquivo (guardado à parte e citado no aviso); (4) a guarda é regravada (uma guarda 8, legível ou não, fica à parte antes); (5) a adoção local leva as triplas (origem `stamped`) e ainda volta atrás se a fila cresceu no meio. A atualização só é dada por concluída quando todo espelho tem o 9 e a trava; enquanto o acervo ainda não tomou nenhum 9 da pasta, toda pasta configurada precisa estar acessível e ter (ou receber, relido) o seu 9 antes de qualquer adoção ou trava, de modo que uma promoção parada no meio só é concluída quando os 9 estão em todos os espelhos. A elegibilidade é o estado da pasta: identidades que vieram de outra pasta ou de servir uma equipe (origem `host`) não impedem; só um acervo que já cortou ou tomou um 9 dessa mesma linhagem não corta de novo. Na primeira adoção de um 9 da pasta (o acervo nunca cortou nem tomou um 9 dela), a revisão não barra (outro aparelho pode ter seguido no 8 por um tempo); depois disso, um 9 mais antigo, de qualquer época, é recusado como qualquer cópia mais antiga. Depois disso uma cópia 8 (escritor antigo por cima da trava, guarda antiga, pendentes do celular) é só **fonte de mudanças** (`Store::take_from_old_copy`), guardada à parte, verificada, depois que os cartões dela foram gravados e antes de seu nome receber a trava ou de ela ser liberada. Só são reaplicadas: a importação de um número que a base não tem, uma tarefa nova de uid que a base não tem e as alterações endereçadas só por número de linha (notas, minutas, análises, vínculos, anexos, Lixeira, edição de tarefa) quando cada número citado é de uma linha **inserida** por uma alteração anterior da mesma cópia nesta mesma reaplicação (o registro de inserções da F2a, nunca um número que um recibo apenas devolveu; um número reaproveitado pela cópia é aprendido de novo, `IdMap::strict`/`relearn`). Um vínculo só é provado pela própria inserção, nunca achado pelas pontas. Configurações, recursos, categorias, projetos, modelos, exemplos e atendimentos viram sempre cartão, e nada que virou cartão é marcado como aplicado. O cartão traz o conteúdo da alteração para ser refeito (`intranet::old_copy_change`: o valor dos feriados, o texto da nota, o registro…), sem números do 8; no celular, que não mostra cartões, o mesmo texto vai nas notas da sincronização (o cartão fica no acervo do celular e não chega ao computador sem mudar o formato do arquivo). Uma falha do registro de inserções depois de aplicar a alteração para a troca antes de publicar, nunca vira cartão. O celular nunca segue uma trava sozinho: recusa antes de qualquer gravação local com "O arquivo da pasta foi atualizado. Escolha em Ajustes o arquivo …", e depois de a pessoa escolher o arquivo novo uma vez troca no 9. Ele lê no máximo seis cópias pendentes por troca (as mais antigas, uma por conteúdo); as demais ficam onde estão, não liquidadas, para as trocas seguintes, com um aviso (nunca postas de lado: podem ter trabalho não enviado), e o envio ao Drive é uma tentativa só, feita apenas se o arquivo do Drive ainda é o que foi lido (nunca uma segunda gravação a partir do que uma releitura mostra). Na **equipe**, todo pedido vai em `RpcRequest::V2`; o principal decodifica antes de abrir o acervo e responde 503 aos cinco pedidos antigos, e também a sincronização e às alterações V2 enquanto o próprio acervo dele estiver no 21 (`HOST_NOT_UPDATED`), antes de mudar qualquer coisa; a época dele é um nonce guardado em `ident_state` (`idents::host_epoch`), e `UpToDate` só sai com a mesma revisão **e** a mesma época (`known_epoch`). O cliente confere todo retrato (inclusive o de `Mutated`) antes de aprender números, guardar quadro ou tirar a entrada da fila; uma alteração on-line aplicada no principal cuja resposta não confere fica na fila com a mesma identidade, sem ser aplicada aqui antes (o reenvio recebe o recibo, sem aplicar duas vezes, e a alteração chega com a cópia seguinte). A cópia portátil leva as triplas e a época, e o acervo feito dela as mantém (origem provisória).
- **Provas das alterações: endereçar por identidade** (F3.0a1–F3.1b2, `src/idrefs.rs`, `src/mapper.rs`, `src/idmap.rs`; regras congeladas no desenho F3 v3, §12). Toda alteração que este Ponte produz leva `refs: Some(Refs)`, mesmo sem sítios: uma prova por número citado na mutação e na base (`Proof::Ident` com a identidade da linha; `Unprovable` para um tipo endereçado sem identidade; `Frame` para uma linha sem identidade de tipo ainda não endereçado, válida só no quadro idêntico `FrameTag{epoch, revision}` ou na reaplicação da própria fila), e `manual_target` na edição de registro manual numerado. `refs: None` só é o caminho antigo na fila antes de `meta.mapped=1`, no diário com revisão `≤ refs_since` e numa cópia doadora ou de nível 1; em qualquer outro lugar vira cartão ("alteração danificada"). Todo receptor roda `Refs::check` (contagem de sítios, tipo e número por sítio, base, `manual_target`) antes de resolver; `Ident` resolve para a linha que a tem, a base resolve no mesmo quadro e para o mesmo (tipo, id) da mutação, e qualquer falha vira cartão com o envelope original (e os bytes): **nada é gravado num alvo não provado** (regra 23); o recurso `None => Ok(id)` do `IdMap` é inalcançável a partir de uma entrada F3. Uma criação só é provada por identidade que `rekey` aplicou a uma linha inserida; no principal, efeito e `carry_log` são gravados juntos, e `rekey`, recibo e limpeza do registro também; uma entrada já tentada pergunta `ReceiptOf` antes de qualquer conferência. `meta.mapped=1` só por `settle_mapping` (origem, nenhuma entrada sem `refs`, `offline_id_map` vazio, nível 2), na transação da adoção. Por tabela e transação, `F = max(id_high, sqlite_sequence, max(id))` antes de qualquer destruição; troca de época não retém nem reserva números. Fonte retirada de uma análise vira `R` + 12 hex de SHA-256 e nunca é resolvida. `version_order = (tempo, identidade, id)` decide versão, nota e análise atuais (`refresh_pointers` na mesma transação de `adopt_triples`, `rekey`, `take_identities_from` e da migração). `manual_target` é resolvido e preso dentro da transação da importação (`import_capture_core`), e um `request_id` já de outro documento é recusado; o cartão reaplica com a prova guardada. `--import-plan` retoma só pela identidade do registro. Identidades que não casam (cópias promovidas em separado, principal restaurado) renovam os códigos do aparelho, e as edições na fila sobre itens existentes viram cartões; nunca se casa pelo número. Celular: `PendingAttach` é gravado antes de o núcleo ver o arquivo, `library_space` é conferido na entrega, a recusa é gravada com o cartão (imediata) ou ligada por `outbox_uid` (tardia), "apagado em outro aparelho" só depois de uma adoção na mesma época que retirou uma linha identificada (senão "não está mais disponível"), e a tela de recuperação (Criar / Anexar a outro registro… / Descartar) grava `recovery_op` antes e é idempotente; o arquivo de espera só é apagado depois de `done` durável ou Descartar. Ainda por fazer (F3.2–F3.4): mapeamento de tarefas, anexos e PDFs, atendimentos, recursos e projetos na adoção.
- **Leituras caras ficam em memória até o acervo mudar.** Cada linha é decifrada pela DPAPI, e a interface redesenha várias vezes por segundo. `Store::cached` guarda o resultado de listas como tarefas, documentos e atendimentos e o descarta a cada gravação, desta conexão ou de outra. Uma leitura nova que seja cara e sem efeitos colaterais deve passar por ele.

**Convenções para quem for alterar o código:**

- Toda alteração do acervo (documentos, versões, tarefas, atendimentos, anexos, notas) passa por `Store`, numa transação `Immediate`, e registra-se com `intranet::record_mutation`. Preferências locais deste computador, como o prazo da Lixeira, ficam de fora e não são sincronizadas. Num computador conectado ou em pasta compartilhada, a função começa por `client_config()` e envia a alteração com `remote_mutate`, como uma `IntranetMutation`.
- Toda tabela nova guarda o conteúdo com `protection::seal`; a proteção contra versões anteriores cobre toda tabela sozinha (`expected_guards` lê a lista do próprio acervo), e uma tabela que pertence a um documento entra também nas proteções de Lixeira de `ensure_write_guards` (`src/storage.rs`). Uma tabela nova de itens endereçados por número entra em `idents::KINDS`.
- Textos para a pessoa ficam em português e dizem o que fazer; comentários e nomes no código ficam em inglês.
- Configurações com segredos não derivam `Debug`; escreva um que oculte o segredo, como em `IntranetConfig`.

## 4. Formatos do acervo e da pasta compartilhada

Hoje: **acervo 22** (`LIBRARY_SCHEMA`, em `src/storage.rs`: o `user_version` do arquivo, as proteções e `ponte_client_schema`), com **conteúdo no esquema 21** (`SCHEMA_VERSION`: o que o retrato e a cópia portátil levam), e **arquivo da pasta compartilhada 9** (`FORMAT_9`, nível `LEVEL` 2, em `src/sharedfolder.rs`; cabeçalho com esquema 22), num arquivo de nome novo ao lado do antigo (`<nome>-formato9.ponte`). Até a pasta ser atualizada (ver a seção 3), este Ponte continua gravando nela o formato 8 (`FORMAT`), igual ao da 0.51. Na equipe, o protocolo é o V2 (`RpcRequest::V2`), nível 2. O nível 1 (F2 sem a F3) nunca foi publicado: F2 e F3.0a1–F3.1b2 saem juntas na 0.52.0 (Ponte de bolso 0.28.0).

O que as versões anteriores fazem:

- **Ponte 0.50/0.51 no computador e Ponte de bolso até 0.27**: leem o nome antigo, encontram a trava (formato 9) e recusam com "O arquivo de sincronização foi gravado por uma versão mais nova do Ponte. Atualize o Ponte." **antes de gravar qualquer coisa** (o celular mostra "… Atualize o Ponte de bolso."); a fila delas fica guardada. Configuradas direto no `-formato9.ponte`, recusam igual. Um escritor antigo que estava gravando no momento da atualização pode ainda sobrescrever a trava uma vez: a próxima troca de um aparelho atualizado guarda essa cópia à parte, aproveita só o que é seguro e põe a trava de volta.
- **Cliente de equipe antigo**: o principal atualizado responde 503 ("O computador principal foi atualizado…") antes de abrir o acervo; o cliente antigo trata como fora de alcance e mantém a fila.
- **Principal antigo**: o cliente atualizado recebe "não entendeu esta mensagem" e trata como fora de alcance (`HOST_WITHOUT_IDENTS`), mantendo a fila.

Quando o formato muda, quem está em equipe atualiza todos os computadores e o celular juntos, **o computador principal primeiro**. Uma versão mais antiga recusa o acervo e o arquivo novos, diz para atualizar e **não grava nada**; um computador já atualizado não salva o item novo num principal antigo e avisa (as mensagens `HOST_WITHOUT_…` de `src/intranet.rs`).

| Acervo / pasta | Versão do Ponte | O que passou a fazer parte |
|---|---|---|
| 15 | não documentada aqui | Recursos e usos (`RESOURCES_SCHEMA`); Ponte de bolso 0.7.0 |
| 16 / 4 | 0.34.0 | `facts` e `proposals` da análise (propostas da IA, `PROPOSALS_SCHEMA`); Ponte de bolso 0.7.2 |
| 17 / 5 | 0.37.0 | Categorias (`CATEGORIES_SCHEMA`) |
| 19 / 6 | 0.39.0 | Planejamento das tarefas: início, fim, estimativa, tarefa pai e avisos (`SCHEDULE_SCHEMA`, no código, é 18, o primeiro esquema que os guarda) |
| 20 / 7 | 0.47.0 | Feriados do acervo (`SETTINGS_SCHEMA`, `library_settings`); Ponte de bolso 0.20.0 |
| 21 / 8 | 0.48.0 | Projetos (`PROJECTS_SCHEMA`); Ponte de bolso 0.21.0 |
| 22 / 8 | 0.52.0 | Só o arquivo do acervo: identidade de cada item (`item_ident`), nota e análise atuais de cada documento (`current_pointer`), origem das identidades (`ident_state`) e proteção de toda tabela contra versões anteriores (`src/idents.rs`). O conteúdo continua no esquema 21 (a pasta segue no 8 até ser atualizada) |
| 22 / 9 (nível 2) | 0.52.0 | Arquivo da pasta de nome novo (`-formato9.ponte`) com a identidade de cada item (`idents`, `ident_epoch`) e trava no nome antigo; piso do formato (formato e nível) por aparelho (`formato-minimo.json`); protocolo da equipe V2 nível 2 (503 para os pedidos antigos e para V2 abaixo do nível 2). Alterações com provas (`refs`, `refs_since`); registros, versões, notas, minutas, análises e vínculos endereçados por identidade (F3.0a1–F3.1b2); Ponte de bolso 0.28.0 |

A cópia portátil (`.pontecopia`) tem formato próprio, hoje **1** (`portable_copy::FORMAT`), e guarda o esquema do acervo que a gravou: um Ponte que conhece um formato ou um esquema menor recusa a cópia e pede para atualizar, sem criar nada. Ao mudar o `CabinetSnapshot`, confira que a ida e volta de `portable_copy::tests::a_round_trip_keeps_every_kind_of_item` continua cobrindo o item novo.

As constantes `*_SCHEMA` ficam em `src/intranet.rs` e dizem a partir de que esquema cada coisa é guardada; uma cópia escrita por um esquema mais antigo não apaga o que este acervo já tem. O texto para a pessoa usuária está em [`README.md`](README.md), seção 6.11.

## 5. Compilar e testar

Toolchain: Rust estável para `x86_64-pc-windows-gnu` (pode ser o conjunto portátil com MinGW) e, para a extensão, Node.js 18 ou mais novo com Playwright. A verificação automática (`.github/workflows/verificacao.yml`) usa o Rust estável no Windows e o Node 22.

```powershell
# check + testes + release, sempre com --locked
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\build.ps1 -Action All
# com um conjunto portátil de ferramentas (cargo, rustup e MinGW), informe a pasta dele:
#   ... -File .\scripts\build.ps1 -Action All -ToolsDirectory <pasta-das-ferramentas>

# só uma etapa
.\scripts\build.ps1 -Action Check     # cargo check --all-targets --locked
.\scripts\build.ps1 -Action Test      # cargo test --all-targets --locked
.\scripts\build.ps1 -Action Release   # cargo build --release --locked

# qualidade (não fazem parte do All; rode antes de publicar)
.\scripts\build.ps1 -Action Lint      # clippy em todo o código; qualquer aviso falha
.\scripts\build.ps1 -Action Format    # confere a formatação (rustfmt), sem alterar arquivos
.\scripts\build.ps1 -Action LintFix   # aplica as correções automáticas do clippy
.\scripts\build.ps1 -Action FormatFix # formata todo o código
.\scripts\build.ps1 -Action AiSmoke   # teste da IA contra um Ollama local de verdade (ignorado no Test)
```

**Só os testes da biblioteca** (o mais rápido): `cargo test --lib`. Para um módulo, acrescente o nome: `cargo test --lib projects`. O fluxo de ponta a ponta do host nativo é o `tests/native_flow.rs` (`cargo test --test native_flow`).

**Testes da extensão** (os de página usam o Chrome instalado):

```powershell
cd extension; npm install; npm test; cd ..
# ou, com um Playwright já instalado em outra pasta:
$env:PONTEPROJ_PLAYWRIGHT_DIR = 'caminho\para\node_modules\playwright'
node --test .\tests\extension\core.test.cjs .\tests\extension\dom.test.cjs .\tests\extension\files.test.cjs .\tests\extension\whatsapp.test.cjs .\tests\extension\package.test.cjs
```

**Testes do Android** (na pasta `mobile/android`, com o JDK e o SDK configurados; veja a [seção 8](#8-ponte-de-bolso-android)):

```
mobile/android/gradlew --no-daemon -q testReleaseUnitTest
```

Onde ficam os testes: os unitários num `#[cfg(test)] mod tests` no fim de cada arquivo de `src/` (os dos projetos, em `src/projects/store_tests.rs`); o fluxo do host nativo em `tests/native_flow.rs`; os da extensão em `tests/extension/`; os do celular em `mobile/android/app/src/test/` e no núcleo `mobile/rust`. Fixtures em `tests/fixtures/` e `tests/extension/*.html`, sempre com dados fictícios. Sem Playwright, os testes de página da extensão se pulam sozinhos; `PONTEPROJ_BROWSER_CHANNEL` escolhe o navegador (padrão `chrome`).

**Um aviso sobre o fim dos testes.** Foi observado que, em algumas máquinas, o processo de teste do aplicativo termina com uma falha do driver gráfico *depois* de todos os testes terem passado (a falha acontece na saída do processo). A contagem `test result: ok` impressa antes dela é o que vale; a falha em si é inofensiva e não indica problema no código.

Se o projeto estiver numa pasta sincronizada (Google Drive, OneDrive), use `$env:CARGO_BUILD_JOBS='2'` ou aponte `CARGO_TARGET_DIR` para fora dela: a compilação paralela pode derrubar a montagem do drive.
## 6. Registrar o host para um binário de desenvolvimento

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File .\scripts\install-native-host.ps1 -Executable .\target\release\ponteproj.exe
```

Para conferir que o executável atende uma extensão, chame-o como o navegador faria, com a origem como argumento e um quadro `ping` na entrada padrão. A resposta deve trazer `"ok":true` e a versão. O `ping` informa também as ações aceitas (`import_extras`, `import_record`).

## 7. Linha de comando e variáveis de ambiente

```powershell
ponteproj.exe                                  # abre a janela
ponteproj.exe --open-document 12               # abre a ficha do documento local 12
ponteproj.exe --templates                      # abre a janela na área Modelos
ponteproj.exe --import-json .\tests\fixtures\capture.json   # importa uma captura em JSON
ponteproj.exe --list "treinamento"             # lista documentos (JSON) que casam com o termo
ponteproj.exe --import-plan plano.json         # cria um registro (ou nenhum), projetos, categorias e tarefas a partir de um JSON (--dry-run simula; --saida ARQ grava o resultado)
ponteproj.exe --export-state --pedido UUID --saida estado.json   # registros e tarefas com identidade, versão e resumo do conteúdo (só lê o acervo)
ponteproj.exe --revise-plan revisao.json      # corrige registro manual e tarefas que já existem, pela identidade e com a versão lida no --export-state (--dry-run simula; --saida ARQ grava o resultado)
ponteproj.exe --sync --saida sincronizacao.json   # troca com a pasta compartilhada sem a janela (senha guardada; recusado com o Ponte aberto)
ponteproj.exe --import-templates modelos.json  # traz instruções, modelos (rascunho; --publicar publica) e exemplos (sempre "não conferido")
ponteproj.exe --export-templates modelos.json  # grava modelos e instruções num JSON versionado (--com-exemplos inclui os exemplos)
ponteproj.exe --serve 0.0.0.0:7878             # computador principal sem janela (imprime a chave)
ponteproj.exe --guide                          # abre o guia do usuário no navegador
ponteproj.exe --guide .\guia.html              # grava o guia como página, sem abrir
ponteproj.exe --native-host                    # atende a extensão pela entrada e saída padrão, como o navegador faz
ponteproj.exe --copia-antes-de-atualizar [PASTA] [--rotulo TEXTO] [--resultado ARQ.txt]   # cópia consistente do acervo, a que os instaladores fazem antes de atualizar
ponteproj.exe --restaurar-copia .\backups\ponte-AAAAMMDD-HHMMSS-….sqlite3   # monta um acervo de recuperação a partir da cópia e abre a janela nele, sem abrir o acervo em uso
ponteproj.exe --version | --help
```

O binário `release` não abre console (subsistema gráfico); para ver a saída de `--list`, `--version` e `--help` num terminal comum, use `target\debug\ponteproj.exe` ou redirecione a saída. `--copia-antes-de-atualizar` usa o backup online do SQLite sobre o acervo aberto só para leitura (sem migrar, sem janela, mesmo de um esquema mais novo e com o Ponte aberto), confere a cópia com `PRAGMA quick_check` e a grava em `PASTA` (padrão: `backups` da pasta de dados, a de `PONTEPROJ_DATA_DIR` quando definida). Sai com 0 (cópia feita, ou ainda não há acervo) ou 1 (mensagem em português na saída de erro, sem arquivo parcial); como o binário `release` não tem console, o mesmo relatório (`ok`, `sem-acervo` ou `erro` na primeira linha, o detalhe na seguinte) vai para `--resultado ARQ.txt` e para `ultima-copia-antes-de-atualizar.txt` ao lado da cópia (esta, por arquivo temporário e renomeação). `--resultado` só aceita um arquivo **novo**: um caminho que já existe, o acervo, o `-wal`/`-shm`, a nota de geração ou qualquer outro arquivo da pasta do acervo (fora de `backups`) é recusado antes de a cópia começar, com código 1, e nada é gravado ali. Um acervo que não pode ser alcançado (disco ou pasta fora do ar, inclusive em `PONTEPROJ_DATA_DIR`) é erro; só a primeira instalação, com a pasta de cima do acervo acessível, responde `sem-acervo`. A cópia é feita em `<nome>.<sufixo>.parcial` (nome exclusivo da execução); restos de execuções anteriores com mais de um dia são apagados no começo da seguinte, e uma cópia que não avança por 60 s (acervo ocupado, ou reiniciada sem parar por quem escreve nele) falha. O instalador interrompido porque a cópia falhou na instalação silenciosa termina com o código **7** do Inno Setup (`PrepareToInstall` recusou), não 8. `Ponte.iss` e `scripts\install-app.ps1` chamam esse comando com o executável novo antes de trocar qualquer arquivo. Existe ainda `--shots PASTA [FILTRO]`, só em compilações com `--features shots` (imagens das telas, sobre um acervo de exemplo; `PONTEPROJ_SHOTS_SIZE` escolhe o tamanho da janela).

### Importar um plano (`--import-plan`)

```powershell
ponteproj.exe --import-plan plano.json [--dry-run] [--saida resultado.json]
```

Cria um registro manual (ou usa um documento que já existe, ou nenhum) e de 1 a 100 tarefas vinculadas a ele, a partir de um JSON; antes, cria os projetos e as categorias que o plano lista e ainda não existem. Há dois exemplos: `tests/fixtures/import-plan-exemplo.json` (registro novo, tarefas, nota e triagem) e `tests/fixtures/import-plan-projeto-exemplo.json` (só um projeto, uma categoria e as tarefas, com `without_document`). `--dry-run` pode vir antes ou depois do arquivo.

**Arquivo.** UTF-8 (com ou sem BOM) ou UTF-16 com BOM (o que o `>` do Windows PowerShell 5 grava); outra codificação é recusada com a explicação de como salvar. Campos desconhecidos são recusados (um erro de grafia não descarta dados em silêncio). Datas são `AAAA-MM-DD` e horários `AAAA-MM-DDTHH:MM`, com zeros à esquerda; as mensagens dizem isso. Nas mensagens, `tasks[1]` é a **primeira** tarefa (a contagem começa em 1); erros de JSON trazem linha e coluna.

- `request_id` (obrigatório): um UUID, sem diferenciar maiúsculas de minúsculas. É a identidade do plano: repetir o mesmo arquivo retoma o registro e as tarefas de onde pararam, em vez de começar outro plano.
- Exatamente um de `document` (cria um registro novo), `document_number` (usa um existente) ou `"without_document": true` (as tarefas ficam **sem documento**, como as criadas em **Tarefas** sem registro; serve para postar só um projeto com as suas tarefas). Dois deles juntos são recusados, e `complete_triage` com `without_document` também (não há registro nem triagem).
  - `document`: `title` (3 a 1000 bytes), `text` (até 500 KB) e `type` (`memorando`, `ligacao`, `email`, `papel`, `reuniao`, `whatsapp` ou `outro`) são obrigatórios; `date` (`AAAA-MM-DD`), `origin`, `note` (até 500 KB) e `categories` (até 10) são opcionais. O número do registro (`MANUAL-…` ou, para `email`, `EMAIL-…`) é dado pelo Ponte.
  - `document_number`: o número como aparece na ficha; a busca ignora maiúsculas, minúsculas e espaços e usa o índice do acervo. Documento inexistente e documento na Lixeira dão mensagens diferentes. (Dois documentos com o mesmo número não existem num acervo: a identidade é única.)
- `tasks` (1 a 100): `title` (até 1000 bytes) e `action` (`triar`, `examinar`, `tomar ciencia`, `baixar documento`, `responder`, `encaminhar`, `pedir complementacao` ou `acompanhar`) são obrigatórios; `notes` (até 32000 bytes), `due_date`, `priority` (`baixa`, `normal`, `alta`, `urgente`; omitida vale `normal`), `assignee` (até 256 bytes), `checklist` (até 100 pares `[concluído, "texto"]`), `scheduled_start` e `scheduled_end` (juntos, o fim depois do início), `estimate_minutes` (0 a 525600), `categories` (até 10) e `project` são opcionais.
- `complete_triage` (opcional, padrão `false`): conclui a triagem automática **do registro que este plano criou**, depois de as tarefas existirem. Só vale com `document`; com `document_number` é recusado.
- `projects` (opcional, até 20): cada um com `name` (obrigatório, até 120 caracteres), `objective` (até 8000 bytes), `assignee` (até 256 bytes), `status` (exatamente `ativo`, `pausado` ou `concluido`, em minúsculas e sem acento; omitido vale `ativo`; `arquivado` e qualquer outra grafia são recusados) e `start_date`/`target_date` (`AAAA-MM-DD`, ano de 1900 a 9999, a data-alvo não antes do início). `categories` (opcional, até 20, no nível do plano): cada uma com `name` (até 40 caracteres); a cor é escolhida como na tela (a menos usada). **Cria se não existe; se existe, não mexe:** o nome é comparado com a mesma chave das telas (sem acentos, maiúsculas e espaços repetidos); um que já existe é usado como está (objetivo, datas e situação do plano não o alteram). Um **arquivado** com o mesmo nome é erro (`projects[1].name: já existe um projeto arquivado…`), como na tela, que não deixa ter dois com o mesmo nome; dois nomes iguais na mesma seção também. O que o plano cria recebe um uid sorteado, como na tela (nunca derivado do `request_id`: duas execuções nunca gravam o mesmo projeto). O limite do acervo (500 projetos, 100 categorias) é conferido antes de gravar.
- `categories` e `project` (das tarefas e de `document.categories`) aceitam o nome (sem diferenciar acentos e maiúsculas) ou o uid. Um nome das seções `projects`/`categories` do próprio plano é aquele item, criado agora ou já existente. Fora delas, um nome desconhecido, ambíguo ou **arquivado** é erro, com o campo e a posição (`tasks[2].categories[1]`); um item arquivado só entra se for indicado pelo uid.

**Saída** (JSON, uma linha, na saída padrão; os erros vão para a saída de erro; os códigos de saída estão na tabela abaixo):

```json
{"ok":true,"request_id":"47f3f62f-404c-4931-ae04-bc7eb1108c07","dry_run":false,"created":true,"applied_elsewhere":false,"ids_provisional":false,
 "document":{"state":"present","state_label":"presente","existing":false,"id":12,"number":"EMAIL-2026/0001","title":"Solicitação de informações","created_now":true},
 "tasks":[{"index":1,"uid":"…","state":"present","state_label":"presente","id":31,"title":"Examinar a solicitação","created_now":true},
          {"index":2,"uid":"…","state":"trashed","state_label":"na Lixeira","id":32,"title":"Preparar resposta","created_now":false}],
 "note":"feita","categories":"nao_solicitada","triage":"concluida_agora","pendencias_manuais":[]}
```

Com `projects` ou `categories`, a saída traz também `project_results` e `category_results`, um por item da seção, na ordem do plano: `{"index":1,"uid":"…","name":"Reunião com fornecedor X","outcome":"created","state":"present","state_label":"presente","created_now":true}`. `outcome` é `created` (o plano o criou, ou o criaria numa simulação) ou `existing` (já estava no acervo e não foi alterado); `uid` é o do item; numa simulação, um que ainda seria criado vem com `uid: null` (o uid é sorteado quando ele é criado). Com `without_document`, `document` é `null`.

`state` de cada item: `present` ("presente"), `trashed` ("na Lixeira"), `missing` ("não existe mais": foi criado e excluído de vez) ou `to_create` ("ainda não criado", numa simulação). `created` diz se **esta** execução gravou algo; `created_now` diz o quê. `note` e `categories` (do registro): `nao_solicitada`, `sera_feita`, `feita` ou `interrompida_nao_repetida`. `pendencias_manuais`: uma frase para cada etapa (nota, categorias, triagem) que uma execução interrompida deixou **iniciada** e que não é refeita: ela pode ou não ter chegado a ser feita, e quem confere e completa é a pessoa, na ficha do documento. `triage`: `nao_solicitada`, `sera_concluida`, `concluida_agora`, `ja_concluida_antes`, `nao_encontrada` (a triagem automática do registro não foi encontrada em aberto: nada foi concluído) ou `interrompida_nao_repetida`. Em modo de equipe (pasta compartilhada ou computador principal) `ids_provisional` é `true`: `id` e `number` são os desta cópia e podem mudar na próxima sincronização; as identidades estáveis são `request_id` (do registro) e o `uid` de cada tarefa. `applied_elsewhere` é `true` quando este computador não tem recibo do plano mas o acervo já mostra os efeitos dele (o plano foi aplicado em outro computador da mesma biblioteca compartilhada): nada é gravado, `created` é `false` e cada item traz o estado atual (o que não está aqui sai como `missing` e não é criado).

**Repetir o comando.** O recibo (tabela local `plan_import_log`, fora do que é sincronizado) é **reservado antes de qualquer gravação**, numa transação própria e com `request_id` único: ele guarda o `request_id`, um resumo do plano normalizado (maiúsculas do UUID, ordem das chaves e espaços não importam), quem o está executando e até onde a execução chegou; nunca ids locais. O mesmo `request_id` com outro conteúdo é recusado. Duas importações não se misturam: enquanto um `--import-plan` grava, ele mantém, até o processo terminar (de qualquer jeito), um bloqueio do sistema operacional sobre o arquivo `importacao-plano.lock` da pasta do acervo; uma segunda importação que não o consegue para na hora com "Já há uma importação de plano em andamento neste computador; tente de novo quando ela terminar" e não grava nada. (O bloqueio usa o mesmo mecanismo da janela única, o de abrir o arquivo sem compartilhamento, que só existe no Windows.) Por isso uma linha do recibo encontrada com o mesmo resumo é sempre uma execução anterior que terminou, e a retomada a continua; o recibo não tem dono nem prazo. `--dry-run` não grava nada e por isso não pega o bloqueio. Se a execução falha antes de gravar qualquer coisa, a reserva é devolvida e o arquivo corrigido pode usar o mesmo `request_id`.

Os projetos e categorias são resolvidos uma vez: **antes** de criar qualquer um, o recibo guarda, numa gravação própria, o uid de cada um (o do que já existe e o sorteado para o que falta; coluna `entries`), e depois marca cada criação feita. Repetições e retomadas respondem por esses uids, mesmo que a pessoa tenha renomeado o projeto depois, e nunca sorteiam outro. Um que não está mais no acervo (apagado depois de criado, ou cuja criação foi feita e o acervo guarda a versão dele) sai como `missing` e não é criado de novo; um cuja criação não chegou a acontecer é criado na retomada, com o mesmo uid; a simulação diz o mesmo que a execução. Se uma tarefa ainda por criar, ou `document.categories` ainda por aplicar, aponta para um item da seção que não existe mais ou que foi **arquivado** depois, o comando recusa antes de gravar, com o campo e a posição (`tasks[2].project: o projeto "…" deste plano não existe mais…` ou `…foi arquivado…`), como faz com o registro: a tarefa não é criada solta nem posta num projeto arquivado. Reativar o projeto e repetir o comando termina o plano. Num computador conectado ao principal, o recibo marca também, antes de cada criação, que ela foi enviada: um item enviado cuja linha ainda não chegou a este computador (a execução caiu, ou a resposta do principal não pôde ser aplicada aqui) **nunca é reenviado** nem sorteado de novo, porque pode já estar no principal, talvez editado; o comando (e a simulação) recusa com o campo e a posição (`projects[1]: o projeto "…" foi enviado ao computador principal…`) e pede para sincronizar e repetir. Depois da sincronização o item está aqui e a repetição termina o plano. Nesse caso a reserva do `request_id` não é devolvida. Sozinho, no computador principal e na pasta compartilhada a criação é aplicada aqui numa transação, e uma criação interrompida que não gravou nada é feita na retomada, com o mesmo uid.

A cada execução, ids, número e títulos são lidos de novo: o registro por `requests` (`request_id` → documento) e as tarefas pelo `uid` (derivado do `request_id` e da posição). Um plano sem nada a criar devolve o estado atual (`created: false`) sem reavaliar categorias, projetos ou números, de modo que renomear uma categoria depois não o quebra. Uma repetição cria o que ainda não foi criado e, em condições normais, não recria o que a pessoa excluiu nem altera o que já existe (ver **Limites**). A nota, as categorias e a triagem são etapas marcadas no recibo **antes** de serem feitas e **depois**: uma etapa que chegou a começar não é refeita (a pessoa pode ter apagado a nota de propósito) e a saída diz `interrompida_nao_repetida`. A triagem só conclui a tarefa automática que o registro trouxe ao ser criado, identificada pelo uid que a **própria execução que criou o registro** guardou no recibo logo depois de criá-lo; numa retomada ela nunca é deduzida, e se o uid não foi guardado ou a tarefa não está em aberto, nada é concluído e a saída diz `nao_encontrada`. Uma etapa iniciada e sem efeito (a execução caiu entre a marca e a gravação) não é refeita e a saída, o código de saída e `pendencias_manuais` pedem a conferência manual: **repetir o comando não completa nota, categorias nem triagem interrompidas**; completa o registro e as tarefas. Num plano com `document_number`, o recibo guarda o código interno de identidade do documento (num acervo que já tem esses códigos; um recibo mais antigo guarda o `request_id` que o criou ou, na falta, o hash de identidade) e a retomada resolve só por ele, nunca pelo `request_id` nem pelo número, que dois registros de aparelhos diferentes podem ter iguais: se os códigos foram renovados depois da execução interrompida (cópia compartilhada ou computador principal promovido ou restaurado em separado) e o documento não é reconhecido, o comando recusa antes de gravar; se o número do arquivo passou a pertencer a outro documento, também. Se ainda falta algo e o registro está na Lixeira ou foi excluído de vez, o comando falha dizendo isso.

**Atomicidade por modo.** Os projetos e as categorias novos são gravados primeiro, cada um pela mesma função da tela (`save_project`, `save_category`), e por isso entram na fila da pasta compartilhada ou vão ao computador principal como qualquer alteração. Acervo só deste computador e computador principal: as tarefas são **uma transação** (todas ou nenhuma, `save_repeated_tasks_counted`); o registro é outra transação (`create_record_with_attachments`), e a nota, as categorias e a triagem são gravações separadas. Pasta compartilhada: o lote do Store não serve (ele recusa os modos que enfileiram e não enfileira), então o registro é uma transação com sua fila e cada tarefa é uma mudança própria, aplicada aqui e enfileirada como nas telas. Computador conectado ao principal: cada mudança é um pedido ao principal (ou vai para a fila se ele estiver fora do ar), igualmente por tarefa.

**Limites.** O que este comando **não** garante:

1. Uma tarefa que foi gravada, e cujo processo morreu **antes** da marca de progresso, e que depois a pessoa excluiu **de vez** da Lixeira, é criada de novo por uma repetição (o mesmo vale para o próprio registro, na janela entre criá-lo e marcá-lo). Uma tarefa que apenas está na Lixeira não é recriada.
2. O mesmo arquivo executado em dois computadores que ainda não sincronizaram entre si cria os itens nos dois. Na sincronização as duas cópias se reconciliam pelo `uid` da tarefa: o replay de uma tarefa cujo `uid` já existe **não cria outra**; se o conteúdo é igual, nada muda; se a pessoa editou a tarefa nesse meio-tempo, os valores do plano **prevalecem** nos campos simples em que diferem (título, ação, situação, prioridade, prazo, responsável e, quando o plano os traz, planejamento e estimativa), os textos (observações) e as listas (checklist, categorias, dependências) são mesclados, e uma observação "Campos alterados nos dois lados" é acrescentada. Ou seja, uma tarefa do plano que foi concluída ou renomeada em um computador pode voltar a "pendente" com o nome do plano. O resumo do plano não viaja: em outro computador, `request_id` reaproveitado com outro conteúdo só é percebido pelo título, texto e tipo do registro novo. **Projetos e categorias** não se reconciliam: cada computador sorteia o uid do que cria, então o mesmo plano em dois computadores que não se viam cria dois projetos com o mesmo nome, e na sincronização um deles passa a se chamar "Nome (2)" (a regra de nomes repetidos das telas). É uma duplicata visível, que a pessoa resolve (as tarefas do plano, que se reconciliam pelo `uid`, ficam num dos dois); nunca uma edição apagada em silêncio. O mesmo acontece quando um computador já tinha, ainda não sincronizado, um projeto com o nome e o plano roda em outro: no primeiro o plano o usa (`existing`) e no outro cria um novo; depois da sincronização um dos dois vira "(2)", e o `existing` dito no primeiro se refere ao projeto que ele tinha.
3. Nada faz do plano inteiro **uma única transação**. Tudo o que pode ser conferido antes (formato, nomes, projetos e categorias arquivados, limites do acervo, referências) é conferido antes de gravar qualquer coisa; uma falha depois disso (disco, acervo ocupado) pode deixar parte do plano. Um plano interrompido tem os projetos, as categorias, o registro e as tarefas concluídos repetindo o mesmo arquivo **no mesmo computador**; a nota, as categorias e a triagem de uma execução interrompida são apenas apontadas para conferência manual (`pendencias_manuais`).

**Validação sem gravar.** O arquivo é lido e conferido sem abrir o acervo; só então o acervo é aberto (como em `--list`) para resolver nomes e números. Um plano inválido ou `--dry-run` não grava nada, nem o recibo; `--dry-run` não altera nem migra o acervo (recusa um acervo de versão anterior, que a janela atualiza, e um acervo inexistente). Funciona com a janela aberta (não passa pela instância única); se o acervo estiver ocupado, a mensagem diz para repetir.

**Console e `--saida`.** O binário `release` não tem console: sem redirecionar, a saída não aparece, e no PowerShell `$LASTEXITCODE` de um executável gráfico não é confiável. Num script, use `--saida resultado.json` e espere o processo. O arquivo é criado, de forma exclusiva, **antes** de o acervo ser tocado: se já existe ou não pode ser criado, nada é importado (código 1). Com sucesso ele traz o mesmo JSON da saída padrão; com erro, `{"ok":false,"erro":"mensagem"}`. Se a importação **foi aplicada** mas o resultado não pôde ser gravado no arquivo, a mensagem diz isso e o JSON completo sai na saída padrão; pode ter ficado um arquivo incompleto no caminho, que deve ser apagado antes de reutilizar o nome. Numa simulação (`--dry-run`) nada foi importado, e a mensagem diz isso.

| Código | Significado |
|---|---|
| 0 | Plano totalmente aplicado, ou já aplicado antes (nada a fazer); também a simulação (`--dry-run`) que funcionou, mesmo que liste `pendencias_manuais` |
| 1 | Falha: nada novo foi aplicado por esta execução (arquivo ou plano inválido, acervo ocupado, outra importação em andamento, `--saida` que já existe ou não pode ser criada, simulação cujo resultado não pôde ser gravado, erro no meio do plano) |
| 3 | A importação **foi aplicada**, mas o resultado não pôde ser gravado em `--saida` (o JSON está na saída padrão) |
| 4 | O registro e as tarefas foram aplicados, mas há etapas a conferir e concluir à mão (`pendencias_manuais`, também impressas na mensagem) |

Um erro no meio de um plano (código 1) pode ter gravado parte dele; repetir o comando retoma o registro e as tarefas.

```powershell
$p = Start-Process .\ponteproj.exe -Wait -PassThru -WindowStyle Hidden `
  -ArgumentList '--import-plan','plano.json','--saida','resultado.json'
$p.ExitCode; Get-Content resultado.json -Raw -Encoding UTF8
```

Para gravar o plano com PowerShell 5, prefira `[System.IO.File]::WriteAllText($caminho, $texto)` ou `Set-Content -Encoding utf8` (o `>` grava UTF-16, que também é aceito).

### Ler o estado (`--export-state`)

```powershell
ponteproj.exe --export-state [--pedido UUID | --documento NUMERO | --projeto NOME | --busca TERMO] [--com-texto] --saida estado.json
```

Só leitura: abre o acervo com uma conexão SQLite somente leitura (`Store::open_read_only`: sem migração e sem nenhuma etapa que grave) e lê tudo numa só transação de leitura, de modo que a resposta é um momento só do acervo mesmo com a janela gravando. Funciona com o Ponte aberto. Um acervo de esquema anterior ao 21 é recusado (abra o Ponte uma vez para atualizá-lo) e um mais novo que o desta versão também (atualize o Ponte). O arquivo do acervo não muda; o SQLite pode deixar ao lado dele o seu registro (`-wal`) vazio, que não carrega nada.

- Filtros (no máximo um): `--pedido` (o `request_id` de um `--import-plan`: o registro que ele criou, por `requests`, e os documentos das tarefas cujo `uid` deriva dele, o que acha também um plano sobre documento existente; uma tarefa do plano sem documento vem em `tasks_without_document`), `--documento` (o número, sem diferenciar maiúsculas e espaços, ou um número que o registro teve neste computador antes de a sincronização o renumerar), `--projeto` (nome, sem diferenciar acentos e maiúsculas, ou uid; arquivados também: vêm só as tarefas do projeto, com os registros delas) e `--busca` (a mesma busca da janela). Sem filtro: todos os documentos fora da Lixeira e as tarefas sem documento.
- **Lixeira:** uma tarefa na Lixeira vem sempre que o registro dela (ou a lista de tarefas sem documento) vem, com `state: "trashed"`. Um registro na Lixeira (com as tarefas dele, todas `trashed`) só vem com `--pedido`, `--documento` ou `--projeto`.
- `--com-texto` inclui o texto de cada registro; sem ele sai só `text_sha256`.
- Opção desconhecida, opção repetida, dois filtros, valor ausente e `--pedido` que não é UUID são recusados, com a opção na mensagem, antes de qualquer arquivo ser criado.
- `--saida` é obrigatório e, como no `--import-plan`, só aceita um arquivo **novo**, criado antes de o acervo ser aberto e nunca na pasta do acervo nem na pasta principal do Ponte (a do ponteiro), nem em pasta dentro delas; no Windows ele recebe, logo ao ser criado, uma lista de acesso só com a conta que executa o comando (`output_private` diz se deu certo). A saída padrão recebe só uma linha de resumo (`{"ok":true,"saida":…,"documents":N,"tasks":N,"problems":N}`), nunca o conteúdo. Erro: `{"ok":false,"motivo":"…","erro":"…"}` no arquivo e código 1.
- Uma linha que não pode ser lida (tarefa ou registro danificado) fica de fora e é descrita em `problems`; o resto sai.

```json
{"ok":true,"format":1,"digest_version":1,"content_in_clear":true,"aviso":"Este arquivo traz conteúdo do acervo em claro…","aviso_provisorio":null,
 "ponte_version":"0.52.0","generated_at":"2026-11-25T13:00:00Z","filter":{"kind":"request","value":"47f3…"},
 "with_text":false,"ids_provisional":true,"idents_stable":true,"project":null,"problems":[],
 "library":"C:\\…\\acervo.sqlite3","library_notice":null,"output_private":true,
 "documents":[{"number":"MANUAL-2026/0008","provisional":false,"request_id":"47f3…","reference":"pedido:47f3…",
   "ident":"9c1e… (32 hex)","title":"…","type":"reuniao","type_label":"Reunião ou despacho verbal","manual":true,
   "version":3,"state":"present","text_sha256":"…","content_sha256":"…",
   "tasks":[{"uid":"e297…","uid_provisional":false,"title":"…","action":"examinar","status":"pendente","priority":"alta",
     "due_date":"","scheduled_start":"","scheduled_end":"","estimate_minutes":0,"reminder_offsets_minutes":[],
     "reminder_date":"","due_source":"","assignee":"","project":"","project_uid":"","categories":[],"category_uids":[],
     "checklist":[[true,"…"],[false,"…"]],"notes":"…","outcome":"","proposal_id":"","document_reference":"pedido:47f3…",
     "parent_uid":null,"dependencies":[],"version":2,"completed_at":null,"state":"present",
     "uid_repeated":false,"content_sha256":"…"}]}],
 "tasks_without_document":[]}
```

**Identidades.** O `uid` da tarefa e a `reference` do registro são os mesmos em todos os aparelhos e em todos os formatos do arquivo da pasta: `reference` é `numero:<número>` para um documento oficial (o número dele não muda) e `pedido:<request_id>` para um registro manual, o `request_id` da criação (`Store::record_creation`; é o `request_id` do plano num registro criado por `--import-plan`). Toda edição de registro manual feita no formulário do computador (`Store::update_manual_document`, o único caminho do computador que grava uma versão nova de um registro existente) leva esse `request_id` nos metadados da versão nova (`creation_request`, desde a primeira edição que muda algo; nunca mostrado em **Mais ▸ Versões**, na exportação aberta nem na busca), e ele viaja com as versões; o celular publicado e o Ponte 0.52.0 o descartam quando editam (as versões que já o têm o guardam); sem nenhuma versão que o leve, vale o `request_id` gravado na própria primeira versão, na ordem em que as versões foram guardadas (`captures.created_at`, que cada acervo põe depois da versão atual qualquer que seja o relógio e que viaja com a versão), com o `request_id` da própria versão como desempate (igual em todo aparelho), nunca o momento da captura (o relógio do aparelho), o número local da linha nem um pedido que uma gravação igual só ligou a uma versão antiga. Por isso a referência não muda com edições no mesmo segundo, de um aparelho com o relógio atrasado, com voltas ao primeiro conteúdo nem com a primeira versão apagada de vez da Lixeira. O limite que resta: se a primeira versão for apagada de vez e nenhuma das outras levar o `creation_request`, o registro passa a ser nomeado pela versão seguinte. Isso acontece com um registro cujas edições foram todas feitas no celular publicado ou no Ponte 0.52.0, ou feitas antes desta versão e nunca depois dela no formulário do computador (um registro criado agora, por exemplo por `--import-plan`, e editado só no celular está nesse caso). O número de um registro manual muda na sincronização. `ident` é a identidade da F3 (`item_ident`): ela só é a mesma nos aparelhos quando `idents_stable` é `true`. É `false` num acervo deixado no esquema 21, numa pasta compartilhada ainda no formato 8 ou que ainda não trocou no formato 9 deste Ponte (o `ident` é sorteado de novo nessas trocas e na que passa a pasta ao formato 9) e num computador conectado que ainda não trocou com o principal; quem endereça pelo `ident` deve ler de novo depois do próximo `--sync` enquanto for `false`. `ids_provisional` é `true` em modo de equipe (o número pode mudar).

**Registro ainda não sincronizado.** `provisional: true` marca um registro cuja criação ainda espera na fila deste computador. O número dele é provisório, e a tarefa de triagem que o Ponte cria sozinha com ele é criada de novo onde a criação é reaplicada, com outro `uid`: ela vem com `uid_provisional: true`. As tarefas de um plano mantêm o `uid` (ele deriva do `request_id`). Com algum registro assim, `aviso_provisorio` pede para rodar `--sync` e exportar de novo antes de usar esses valores.

**Resumo do conteúdo.** `version` é a versão do item (`item_versions`). `content_sha256` é o SHA-256 do **conteúdo comparável** (`src/content_digest.rs`, ao lado de `edit_check`), sobre uma lista explícita de campos com versão (`digest_version`; um campo novo da tarefa só entra mudando a lista e a versão juntas, e um teste fixa os campos de `Task`). O do registro são o tipo, o título, a origem, a data e o texto (o que o formulário edita; número, momento da captura e quem registrou ficam de fora). O da tarefa são os campos exportados acima menos os carimbos, com a hora de conclusão só enquanto a tarefa não está concluída (como `same_task_read`), o registro pela `reference` e a tarefa-mãe e as dependências pelo `uid`: nunca um número local nem o `ident`. Assim o resumo é o mesmo nos aparelhos, antes e depois de qualquer troca (inclusive no formato 8 e na passagem ao 9), e uma versão maior com o mesmo `content_sha256` é só a versão que andou (uma reaplicação, uma cascata); outro resumo é uma mudança depois da leitura. Quando uma dessas referências não pode ser nomeada (registro manual sem nenhum `request_id`, de antes dos pedidos; dependência sem `uid`), `content_sha256` da tarefa sai `null`. `uid_repeated` marca um `uid` que está em mais de uma linha. `project` traz o projeto (`uid`, `name`, `status`, `version`) quando o filtro é `--projeto`.

### Revisar o que foi postado (`--revise-plan`)

```powershell
ponteproj.exe --revise-plan revisao.json [--dry-run] [--saida resultado.json]
```

Corrige o que já existe no acervo: o título, o texto, a origem e a data de um registro manual, os campos das tarefas, a conclusão e a reabertura; manda registro ou tarefa para a Lixeira; e cria tarefas novas no registro, como o `--import-plan` cria. O `--import-plan` continua só criando. O exemplo é `tests/fixtures/revise-plan-exemplo.json`, sobre o registro de `import-plan-exemplo.json`; os valores de `version` e `content_sha256` dele são ilustrativos: use os que o seu `--export-state` der.

O caminho é sempre: `--export-state` (lê cada item com a versão e o `content_sha256`), a revisão montada com esses valores, `--revise-plan --dry-run`, a cópia de segurança e `--revise-plan`.

**Arquivo.** As regras do `--import-plan`: UTF-8 (ou UTF-16 com BOM), campos desconhecidos recusados, datas `AAAA-MM-DD`, mensagens com o campo e a posição (`changes.tasks[1]` é a primeira mudança de tarefa e `tasks[1]` a primeira tarefa nova).

- `request_id` (obrigatório): um UUID **novo**, próprio desta revisão (nunca o do plano que criou o registro).
- `changes` (obrigatório):
  - `document`: o registro, pela `reference` que o `--export-state` deu (`pedido:<request_id da criação>` para um registro manual; o número de um registro manual muda na sincronização e não serve), com a `version` e o `content_sha256` lidos; e, opcionais, o que muda: `title`, `text`, `origin` e `date` (`""` tira a data). Campo ausente não é tocado; o tipo do registro não muda.
  - `trash_document: true`: manda o registro para a Lixeira (restaurável; nunca exclusão definitiva). Exige `changes.document` sem `title`, `text`, `origin` e `date`, e nenhuma tarefa nova.
  - `tasks` (até 100): cada mudança tem o `uid`, a `version` e o `content_sha256` lidos, e uma destas: `set` (só os campos informados: `title`, `action`, `notes`, `due_date`, `priority`, `assignee`, `checklist` — trocada inteira —, `scheduled_start` e `scheduled_end` — juntos —, `estimate_minutes`, `categories` — trocadas inteiras, por nome ou uid — e `project` — nome ou uid, ou `""` para tirar a tarefa do projeto); `status` (`concluida` conclui, como a caixa da lista; `pendente` reabre uma tarefa concluída), que pode vir junto com `set`; ou `trash: true` (Lixeira, sozinho). A mesma tarefa aparece uma vez só.
- `tasks` (opcional, até 100): tarefas novas, no formato do `--import-plan`, no registro de `changes.document`. Elas são criadas pelo próprio `--import-plan`, sob o `request_id` da revisão: o `uid` de cada uma deriva dele, e `--export-state --pedido <request_id da revisão>` as acha.

**Cada mudança sozinha.** Cada mudança é conferida e gravada sozinha, pela função da tela correspondente: o formulário do registro manual (`update_manual_document_expecting`, que deixa o texto anterior em **Mais ▸ Versões**), o formulário da tarefa (`save_task_checked` sobre a versão conferida; `save_task_clearing_project` quando `project` é `""`), a caixa de concluir da lista (`complete_task` e `reopen_task`, para `status` sozinho) e a Lixeira (`trash_item`). Com `set` e `status` juntos, é uma só gravação do formulário da tarefa, com a situação trocada como a lista a troca. Por isso, na pasta compartilhada cada mudança é uma alteração da fila (gravada junto com o efeito), num computador conectado ela vai ao principal, e as provas de identidade da F3 são as de uma gravação feita na tela. Antes de gravar, o conteúdo salvo agora (o `content_sha256` que o `--export-state` daria, calculado pelo mesmo código) é comparado com o lido, com a regra das telas (`edit_check`):

- igual: a mudança entra, mesmo que a versão tenha andado (só carimbos mudaram), e é gravada sobre a versão de agora;
- diferente: a mudança é recusada com "alterado depois da leitura; leia de novo" (`motivo: alterado_depois_da_leitura`), e só ela;
- o item já está como a mudança pede: nada é gravado (`unchanged`, `ja_estava_assim`), qualquer que seja a leitura.

Também são recusadas sozinhas: tarefa cujo `uid` está em duas linhas (`uid_repetido`, como a F3.2 recusa nas telas), item não encontrado (`nao_encontrado`) ou na Lixeira (`na_lixeira`), documento do SIGADOC, e-mail importado ou conversa importada (`nao_manual`), referência que leva a dois registros (`referencia_ambigua`), registro manual nomeado pelo número (`referencia_por_numero`), `status: pendente` numa tarefa que não está concluída (`situacao`) e a recusa da própria gravação (`recusado_pelo_acervo`, com a mensagem da tela, como "Conclua as tarefas anteriores antes de concluir esta."). A ordem é: o registro, as tarefas na ordem do arquivo, a Lixeira do registro (depois das tarefas dele) e as tarefas novas.

Nada é gravado, nem o recibo, quando o arquivo tem um problema que quem o escreveu pode corrigir: a forma, um valor, um nome de categoria ou de projeto desconhecido, ambíguo ou arquivado (`changes.tasks[2].set.categories[1]`), tarefas novas que o `--import-plan` recusaria.

**Saída** (JSON numa linha, na saída padrão e em `--saida`):

```json
{"ok":true,"request_id":"9a8b7c6d-…","dry_run":false,"repeated":false,"ids_provisional":false,"content_in_clear":true,"aviso":"…",
 "document":{"reference":"pedido:47f3f62f-…","number":"EMAIL-2026/0001","title":"Solicitação de informações","state":"present","manual":true},
 "applied":[{"path":"changes.document","target":"document","reference":"pedido:47f3f62f-…","uid":null,"title":"Solicitação de informações","operation":"edit",
             "version_read":2,"version_now":2,"version_after":3,"diff":["text: \"Verificar os dados…\" → \"Verificar os dados…\""],"motivo":null,"reason":null}],
 "unchanged":[],
 "refused":[{"path":"changes.tasks[2]","target":"task","reference":null,"uid":"aba1dcec-…","title":"Preparar resposta","operation":"status",
             "version_read":1,"version_now":2,"version_after":null,"diff":["status: \"pendente\" → \"concluida\""],
             "motivo":"alterado_depois_da_leitura","reason":"alterado depois da leitura; leia de novo. …"}],
 "new_tasks":{"…":"a saída do --import-plan para as tarefas novas"}}
```

`operation`: `edit`, `status`, `trash` ou `create` (as tarefas novas, `path: "tasks"`). `diff` diz, campo a campo, o que muda de quê para quê, com o nome do campo do arquivo; de um texto longo mostra o trecho onde a diferença começa e os tamanhos. `version_read` é a do arquivo; `version_now`, a do item quando a mudança foi conferida; `version_after`, a depois da gravação. `--dry-run` dá o mesmo relatório (o que seria aplicado vem em `applied`, com a diferença) e não grava nada, nem o recibo; não pega a trava nem migra o acervo. O resultado traz conteúdo do acervo em claro (títulos e trechos do que muda): o `--saida` é criado como no `--export-state` (arquivo novo, antes de tocar o acervo, fora das pastas do Ponte, só para a conta que executa); recusa: `{"ok":false,"motivo":"…","erro":"…"}`.

**Recibo.** A tabela local `plan_revision_log` (fora do que é sincronizado; o progresso e o resultado ficam selados, como o resto do acervo) é reservada antes da primeira gravação, com o `request_id` único e um resumo da revisão normalizada. Ela marca cada mudança antes de gravá-la e guarda o que a mudança deu. A mesma revisão de novo devolve o resultado gravado (`repeated: true`) e não aplica nada, mesmo que os itens tenham mudado depois; uma revisão interrompida continua de onde parou (uma mudança iniciada e não marcada é conferida de novo: se o item já está como ela pede, conta como aplicada pela execução anterior); o mesmo `request_id` com outro conteúdo é recusado. O `request_id` de um `--import-plan` é recusado pela revisão, e o de uma revisão pelo `--import-plan`. A revisão usa a trava do `--import-plan` (`importacao-plano.lock`): uma importação e uma revisão nunca rodam juntas neste computador. Funciona com a janela aberta. Num outro computador, que não tem o recibo, uma revisão que já chegou pela sincronização responde `unchanged` para o que já está como ela pede.

| Código | `--revise-plan` |
|---|---|
| 0 | Todas as mudanças aplicadas ou já como pedido (ou, na simulação, que seriam); também a repetição de uma revisão sem recusas |
| 1 | Falha: nada novo aplicado por esta execução, salvo a parte de uma revisão que parou no meio (arquivo inválido, nome a corrigir, `request_id` já usado, acervo ausente ou ocupado — repetir continua de onde parou —, outra importação ou revisão em andamento, `--saida` inválida) |
| 3 | A revisão foi aplicada, mas o resultado não pôde ser gravado em `--saida` (o JSON está na saída padrão) |
| 8 | O relatório tem mudanças recusadas (`refused`); as outras foram aplicadas (ou seriam, na simulação). O relatório inteiro foi gravado, e a saída de erro diz quantas |

### Sincronizar por comando (`--sync`)

```powershell
ponteproj.exe --sync --saida sincronizacao.json
```

Faz a troca com a pasta compartilhada que **Sincronizar agora** faz (`Store::sync_with_folders`), sem a janela, para o celular receber o que um script postou.

- Só no modo pasta compartilhada, com a senha guardada neste computador. Nos outros modos responde `{"ok":true,"synced":false,"motivo":"sem_pasta_compartilhada","mensagem":…}` (código 0) e não grava nada. Com a pasta compartilhada mas sem a senha guardada, recusa (`sem_senha_guardada`, código 1): não há o que sincronizar por comando, porque ele não pede nada.
- **Nunca com a janela aberta.** Toda janela abre, compartilhado, o `janelas.lock` da pasta do acervo e o mantém enquanto vive, tenha ou não o `janela.lock` (a janela que abriu depois de uma entrega sem resposta, a que não pôde usar a trava, a das imagens de telas). Antes de abrir o acervo, o comando abre sem compartilhamento o `comando-sincronizar.lock` (onde escreve o número do processo, a hora de início e o prazo), o `janelas.lock` e o `janela.lock` (`single_instance::acquire_for_command`), e os mantém até terminar, soltando o seu por último; o sistema os solta quando o processo acaba, de qualquer jeito. Uma trava ocupada é tentada de novo algumas vezes antes da resposta (outro processo pode só estar olhando). Com qualquer janela aberta, responde "O Ponte está aberto neste computador. Feche o Ponte ou use Sincronizar na janela." (`janela_aberta`, código **6**) e não toca em nada; com outro `--sync` em andamento, para (`comando_em_andamento`). Um Ponte aberto **durante** o comando não consegue o `janelas.lock` e, se confirma que o `comando-sincronizar.lock` está mesmo preso (outro programa segurando o `janelas.lock`, como um cliente de nuvem, não conta: a janela abre sem presença, como com o `janela.lock`), espera até 30 s que ele termine e então abre; se ele ainda não terminou, não abre e diz qual é o processo (PID e início, só enquanto a trava está presa: o que um comando que já acabou deixou nunca é citado), até quando ele termina sozinho e como encerrá-lo (Gerenciador de Tarefas ou `taskkill /PID N`); o aviso aparece em caixa de diálogo ao abrir o Ponte sem argumentos, com `--open-document` ou `--templates`, e na saída de erro.
- **Prazo.** O comando termina em até 15 minutos (`cli_sync::DEADLINE`). Passado o prazo, ele grava `prazo_esgotado` (código **7**) e o processo acaba, o que deixa o acervo e a pasta como uma sincronização interrompida naquele momento deixaria (cada etapa grava em transação, os arquivos da pasta são trocados inteiros): o acervo deste computador não é substituído, e o que já tinha sido gravado na pasta fica lá. Como a troca é inteira a cada vez, uma que precise de mais de 15 minutos nunca termina por comando: use **Sincronizar** na janela, que não tem prazo. A biblioteca temporária que a troca monta (`temp\sync-<id>.sqlite3`) fica para trás nesse caso; cada `--sync` apaga as que encontrar, já com as travas presas (nenhuma outra troca do acervo pode estar usando). Uma falha interna da troca (pânico) responde `erro_interno`, código 1, e solta as travas.
- Um erro da troca já começada nunca diz "Nada foi sincronizado": diz que o acervo deste computador não foi substituído e que o que já tinha sido gravado na pasta fica lá.
- Lê o modo e a senha por uma conexão somente leitura e **nunca migra**: o acervo precisa estar no esquema desta versão (22). Um acervo anterior é recusado ("abra o Ponte uma vez para atualizá-lo"), um mais novo também ("atualize o Ponte"), com `versao_do_acervo`.
- **Nunca substitui o acervo** (`allow_replace = false`). Se a troca pedir uma decisão da pessoa (entrar numa pasta tendo documentos próprios, cópia de segurança que não é boa), o comando para sem substituir nada, diz que é preciso abrir o Ponte e sincronizar pela janela (`precisa_de_decisao`, código **5**).
- A resposta traz o resumo da tela (`summary`) e o que está por trás dele: `written_to` (pastas gravadas), `unreachable` (fora de alcance), `unwritten` (não regravadas), `conflicts_created` (cartões de **Edições em conflito** criados por esta troca) e `conflicts_pending` (todos os que esperam decisão), `notes` (entre elas as cópias guardadas à parte, com o caminho), `preserve_failed`, `unsettled`, `renumbered` (registros que mudaram de número), `pushed`, `merged_foreign`, `imported_new`, `imported_changed`, `revision`, `outbox_pending`, `promotion_wait` e `promoted`. Feita a troca, ela é informada como feita: `conflicts_pending` e `outbox_pending` saem `null` se não puderem ser contados depois.
- `--saida` funciona como no `--export-state` (arquivo novo, criado antes de tocar o acervo, fora das pastas do Ponte, só para a conta que executa). A saída padrão recebe uma linha curta (`{"ok":true,"synced":…,"saida":…}`). Se a troca foi feita e o arquivo não pôde ser gravado, a resposta inteira vai para a saída padrão e a mensagem diz que a sincronização FOI feita.

**Recusas.** Toda recusa grava `{"ok":false,"motivo":"…","erro":"…"}`. `motivo`: `janela_aberta`, `comando_em_andamento`, `trava_indisponivel`, `sem_acervo`, `sem_senha_guardada`, `versao_do_acervo`, `acervo_ocupado`, `saida_invalida`, `precisa_de_decisao`, `prazo_esgotado`, `erro_interno` ou `erro` (qualquer outra falha, como pasta ou senha recusada).

| Código | `--export-state` | `--sync` |
|---|---|---|
| 0 | Estado gravado | Troca feita, ou nada a sincronizar por comando (`synced: false`) |
| 1 | Falha (opção, acervo ausente, de outra versão ou ocupado, `--saida` inválida) | Falha, sem nada substituído (senha não guardada, outro `--sync`, acervo de outra versão, pasta ou senha recusada) |
| 5 | — | A troca precisa de uma decisão da pessoa: abra o Ponte |
| 6 | — | O Ponte está aberto neste computador |
| 7 | — | Passou do prazo e foi encerrado |

`--restaurar-copia ARQUIVO` não abre o acervo em uso (funciona quando ele já não abre): faz o mesmo que **Ajustes ▸ Cópia de segurança ▸ Restaurar cópia…** (veja a seção 3), imprime a pasta montada e abre a janela nela; uma recusa (cópia de outra conta do Windows ou danificada, de um Ponte mais novo, arquivo que não é cópia do acervo, cópia portátil ou arquivo de sincronização) sai com 1, mostra a mensagem também numa caixa de diálogo no binário `release`, e não deixa pasta nenhuma. Ele segue o ponteiro só para saber onde fica a pasta principal. `--copia-antes-de-atualizar` copia o acervo **em uso** (o do ponteiro), com a mesma saída, os mesmos códigos e os mesmos nomes de sempre.

**Cópias de Ajustes ▸ Cópia de segurança.** "Fazer cópia agora" grava `backups\ponte-<data UTC>-<id>.sqlite3` com o mesmo motor conferido de `--copia-antes-de-atualizar` (`upgrade_backup::backup_named`). A cópia automática do dia grava `backups\automaticas\automatica-AAAAMMDD-HHMMSS.sqlite3` e registra cada uma em `backups\automaticas\manifesto.json` (validado: versão, nomes, sequências) com tamanho, SHA-256 e se é uma cópia boa: só conta como boa a que passa na mesma conferência da restauração (`recovery::verify_sealed_strict`); a que não passa fica guardada, o cartão diz a tabela e o registro danificados, e nada é apagado. Só depois de registrar uma cópia nova boa, apaga das registradas as que passam das 7 de maior sequência de publicação (nunca pelo relógio) e da mais antiga de cada uma das últimas 4 semanas; só conta para essas vagas (e no cartão) o arquivo que ainda tem o tamanho e a hora de modificação registrados, e o apagamento abre o arquivo sem seguir ligações nem junções (`FILE_FLAG_OPEN_REPARSE_POINT`, só arquivo comum, só dentro da pasta) e confere o SHA-256 pelo mesmo identificador que o apaga (`FileDispositionInfo`, sem compartilhar escrita nem exclusão); a cópia recém-feita nunca sai, e nada sai quando o relógio voltou. Antes de copiar, exige espaço para a cópia mais uma reserva (`auto_backup::needed_space`: um quarto do acervo, pelo menos 256 MB), senão "Sem espaço". Cada cópia é anunciada no manifesto (`pendente`) com o nome exato e o tamanho e SHA-256 da cópia pronta, logo antes de receber esse nome (`upgrade_backup::backup_exact`); a execução seguinte só adota esse arquivo exato, aberto uma vez sem seguir ligações (`open_owned`), idêntico ao anunciado e aprovado no `quick_check` e na conferência da restauração com esse identificador aberto (senão fica sem registro e o dia ganha uma cópia nova), e uma cópia de hoje já registrada conta pelo dia mesmo sem a data gravada no estado. "Fazer cópia agora" e a cópia guardada antes de uma substituição passam pela mesma conferência e dizem quando não são cópias boas. Nunca apaga o que o manifesto não registra, nem nada fora dessa pasta, nem depois de uma falha; um manifesto ilegível é posto de lado (`manifesto-ilegivel-….json`) e nada é apagado. Liga/desliga e o último resultado ficam em `copia-automatica.json`, na pasta do acervo; `copia-em-andamento.lock` vale do "está na hora?" até o registro do resultado, e o liga/desliga também a respeita.

Variáveis de ambiente: `PONTEPROJ_DATA_DIR` (outra pasta de dados, sempre em disco local; vence o ponteiro do acervo em uso), `PONTEPROJ_JANELA_DE_RECUPERACAO` (posta pelo próprio Ponte na janela de um acervo de recuperação; não defina à mão), `PONTEPROJ_AI_TOKEN` (chave da IA sem gravá-la), `PONTEPROJ_NO_UI` (o host não abre a janela após importar; útil em testes), e, nos testes da extensão, `PONTEPROJ_PLAYWRIGHT_DIR` e `PONTEPROJ_BROWSER_CHANNEL`.

## 8. Ponte de bolso (Android)

O celular usa o mesmo núcleo em Rust (`mobile/rust`, que depende da biblioteca do Ponte sem a janela) e uma interface em Kotlin (`mobile/android/app/src/main/java/io/github/demusis/ponte/`). `PhoneWords.kt` adapta para o celular os textos que o núcleo escreve para o computador; `Controller.kt` guarda o estado e a trava do aplicativo; `SyncRunner.kt` faz a sincronização pedida e a automática.

```
bash mobile/build-android.sh              # núcleo (arm64) + APK
bash mobile/build-android.sh --rust-only  # só o núcleo, copiado para jniLibs
mobile/android/gradlew --no-daemon -q testReleaseUnitTest
```

O script usa as ferramentas portáteis do projeto, quando existem (variável `PONTE_DEVTOOLS`), ou o que estiver instalado: `ANDROID_HOME` (SDK), `JAVA_HOME` (JDK 17), o NDK mais novo do SDK e o alvo `aarch64-linux-android` do Rust. O APK sai em `mobile/android/app/build/outputs/apk/release/app-release.apk`. A chave de assinatura fica fora do repositório; sem ela, o build usa a chave de depuração e avisa. Mais detalhes, e o que cada versão do celular faz, em [`mobile/README.md`](mobile/README.md).

## 9. Publicar uma versão

1. Atualize `version` em `Cargo.toml` **e** em `Cargo.lock` (entrada `ponteproj`). Se a extensão mudou, atualize `"version"` em `extension/manifest.json` e `extension/package.json`. Se o celular mudou, `versionName` e `versionCode` em `mobile/android/app/build.gradle.kts`. Nunca altere `manifest.key`, `extension-id.txt` ou `extension-key.txt`.
2. `build.ps1 -Action All` (e, antes de publicar, `Lint` e `Format`) e copie o `ponteproj.exe` recém-compilado para `dist\ponteproj.exe`: o instalador empacota o que estiver em `dist\`, e o executável novo está na pasta de destino do Cargo (`target\release`, ou a pasta de `CARGO_TARGET_DIR`, se você a definiu). Confira com `dist\ponteproj.exe --version`. Escreva as notas da versão num arquivo local, fora do repositório: ele vira o texto da Release.
3. `scripts\build-installer.ps1` gera `dist\Ponte-Setup-X.Y.Z.exe` e a cópia de nome fixo `dist\Ponte-Setup.exe` (Inno Setup 6: `winget install JRSoftware.InnoSetup`).
4. `scripts\build-webstore-package.ps1` gera `dist\ponte-extensao-webstore-A.B.C.zip`; envie no painel da Chrome Web Store (ficha, privacidade e roteiro em [`extension/WEBSTORE.md`](extension/WEBSTORE.md)).
5. `gh release create vX.Y.Z dist\Ponte-Setup-X.Y.Z.exe dist\Ponte-Setup.exe dist\ponte-extensao-webstore-A.B.C.zip --notes-file <arquivo-de-notas>`.

O `Ponte-Setup.exe` de nome fixo sustenta o link direto do topo do [`README.md`](README.md) (`releases/latest/download/Ponte-Setup.exe`): sem ele na Release mais recente, o link quebra.

A extensão publicada na loja tem ID próprio (`hhppmkbmainkdfmcfeaanknlnfgihnah`), diferente do da versão carregada da pasta (`ecllnakmppjinmednoikimbpnbgbimhg`). A chave privada da extensão **não está no repositório** e deve ficar em local seguro.

## 10. O que está no repositório

Só o necessário para compilar, instalar e publicar o aplicativo e a extensão: `src/` e `Cargo.*` (aplicativo), `extension/` (extensão), `mobile/` (celular), `assets/` e `build.rs` (ícone), `installer/` e `scripts/` (instalador, host nativo, pacote da loja), `tests/` (fluxo nativo e extensão, com fixtures fictícias), `.github/` (verificação automática), `extension-id.txt`, `extension-key.txt` e `extension-store-id.txt` (identidades públicas da extensão), além do [`README.md`](README.md), deste arquivo, do [`GUIA_DO_USUARIO.md`](GUIA_DO_USUARIO.md), da [`LICENSE`](LICENSE) e de [`extension/WEBSTORE.md`](extension/WEBSTORE.md) e [`extension/PRIVACIDADE.md`](extension/PRIVACIDADE.md).

Os instaladores e as notas de cada versão estão nas [Releases](https://github.com/demusis/ponteproj/releases). Documentos de planejamento e a chave privada da extensão ficam fora do repositório.
