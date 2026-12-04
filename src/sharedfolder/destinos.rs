//! O contrato de entrada, a descoberta do destino de uma pasta e a regra do
//! piso (desenho do fechamento §1.2, §1.4 e §1.7, etapa N3b1): funções puras
//! sobre a pasta. Nada aqui grava; a troca (N3b2) usa [`descobrir`], que
//! guarda o que abriu para não abrir de novo.
//!
//! O destino 1 é `<raiz>.ponte` (formato 8), o 2 é `<raiz>-formato9.ponte`
//! e o destino N, de 3 em diante, é `<raiz>-g<N>.ponte`.
use super::*;
use crate::folder_health::{destination_name, destination_of, NomeDeDestino};
use crate::formatfloor::Floor;
use crate::storage::{FOLDER_CONTENT_SCHEMA, FOLDER_HEADER_SCHEMA, LIBRARY_SCHEMA, SCHEMA_VERSION};

/// O nível das cópias que moram em `<raiz>-g<N>.ponte`.
pub const NIVEL_DESTINO: u32 = 3;

/// O primeiro `-g<N>`: nasce da subida, com a senha de sempre. Os maiores só
/// nascem de uma troca de senha.
pub const PRIMEIRO_DESTINO: u32 = 3;

/// O que o contrato (§1.4) manda para um par (formato, nível).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrato {
    /// O esquema no cabeçalho: o exato no formato 9, o máximo antes dele.
    pub cabecalho: i64,
    /// O maior esquema do conteúdo.
    pub conteudo: i64,
}

/// A tabela do contrato de entrada, num só lugar; `None`: um par que este
/// Ponte não conhece.
pub fn contract(format: u32, level: u32) -> Option<Contrato> {
    let (cabecalho, conteudo) = match (format, level) {
        (1..=FORMAT, 0) => (FOLDER_CONTENT_SCHEMA, FOLDER_CONTENT_SCHEMA),
        (FORMAT_9, 0..=2) => (FOLDER_HEADER_SCHEMA, FOLDER_CONTENT_SCHEMA),
        (FORMAT_9, NIVEL_DESTINO) => (LIBRARY_SCHEMA, SCHEMA_VERSION),
        _ => return None,
    };
    Some(Contrato {
        cabecalho,
        conteudo,
    })
}

/// O que o cabeçalho em claro diz, sem autenticar nada: serve para escolher
/// a mensagem e propor um nome, nunca para escolher base, subir o piso ou
/// fazer gravar (RF16).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Pista {
    pub format: u32,
    pub level: u32,
    pub destino: u32,
    pub points_to: String,
    pub lineage: String,
    pub em_preparo: String,
    pub written_at: String,
}

/// A pista do arquivo em `path`, de qualquer versão; `None` quando ele não
/// existe ou não começa como um arquivo de sincronização.
pub fn read_hint(path: &Path) -> Option<Pista> {
    let line = header_line(path).ok()??;
    let header: Header = serde_json::from_slice(&line[MAGIC.len()..]).ok()?;
    Some(Pista {
        format: header.format,
        level: header.level,
        destino: header.destino,
        points_to: header.points_to,
        lineage: header.lineage,
        em_preparo: header.em_preparo,
        written_at: header.written_at,
    })
}

/// O destino de uma cópia: o do campo ou, sem ele, o do formato.
fn destino_da_copia(header: &Header) -> u32 {
    match header.destino {
        0 if header.format >= FORMAT_9 => 2,
        0 => 1,
        destino => destino,
    }
}

/// Lê e autentica uma cópia ou um marcador, até o nível dos destinos. Os
/// leitores da troca continuam recusando acima de [`LEVEL`].
fn abrir(path: &Path, senha: &str) -> Result<Option<Found>> {
    read_any_within(path, senha, NIVEL_DESTINO)
}

/// Como um `<raiz>-g<k>.ponte` foi achado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Situacao {
    /// Cópia autenticada que pode ser a do destino atual.
    Copia(Box<Header>),
    /// Não abre com a senha atual (ou está danificado, ou não pôde ser lido).
    NaoAbre,
    /// Acima do piso e sem senha nova desde a última troca (V1).
    SemSenhaNova,
    /// Cópia de uma troca de senha ainda não finalizada.
    EmPreparo,
    Marcador,
    /// Autenticado, mas diz ser de outro destino.
    ForaDoLugar,
    OutraLinhagem,
    /// Abaixo do destino do piso.
    Anterior,
    /// Formato, nível ou esquema que o contrato não admite num destino.
    ForaDoContrato,
    /// O cabeçalho diz um formato ou nível que este Ponte não conhece.
    MaisNovo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arquivo {
    /// O número do nome.
    pub destino: u32,
    pub caminho: PathBuf,
    pub situacao: Situacao,
    pub pista: Option<Pista>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listagem {
    /// Os `-g<k>` presentes, do menor para o maior.
    pub arquivos: Vec<Arquivo>,
    /// O destino que este espelho oferece.
    pub oferecido: Option<u32>,
    /// O maior destino anunciado por um marcador autenticado.
    pub anunciado: Option<u32>,
    /// Nomes `-g…` que não são nomes de destino (V7): só para o cartão.
    pub fora_do_numero: Vec<String>,
}

impl Listagem {
    pub fn destinos(&self) -> Vec<u32> {
        self.arquivos.iter().map(|a| a.destino).collect()
    }

    /// Os destinos achados em `situacao`.
    pub fn com(&self, situacao: &Situacao) -> Vec<u32> {
        self.arquivos
            .iter()
            .filter(|a| a.situacao == *situacao)
            .map(|a| a.destino)
            .collect()
    }

    /// O destino anunciado cujo arquivo ainda não chegou a este computador:
    /// ele não pode ser criado aqui.
    pub fn ainda_nao_chegou(&self) -> Option<u32> {
        self.anunciado.filter(|anunciado| {
            self.oferecido.is_none_or(|k| k < *anunciado)
                && self.arquivos.iter().all(|a| a.destino != *anunciado)
        })
    }

    /// Anota o destino que um marcador autenticado anuncia.
    fn anunciar(&mut self, raiz: &str, header: &Header, moved_to: &str, selecao: &Selecao<'_>) {
        if selecao.linhagem.is_none_or(|l| l == header.lineage)
            && header.destino >= PRIMEIRO_DESTINO
            && header.em_preparo.is_empty()
            && moved_to.eq_ignore_ascii_case(&destination_name(raiz, header.destino))
        {
            self.anunciado = self.anunciado.max(Some(header.destino));
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Descoberta {
    /// A pasta não pôde ser listada: nunca "nenhum `-g<k>`" (V8).
    EspelhoFora(String),
    Listada(Listagem),
}

/// O que o aparelho já escolheu: a linhagem (`None`: ainda nenhuma) e o piso.
#[derive(Clone, Copy, Debug)]
pub struct Selecao<'a> {
    pub linhagem: Option<&'a str>,
    pub piso: Floor,
}

fn nomes_da_pasta(pasta: &Path) -> std::io::Result<Vec<String>> {
    let mut nomes = std::fs::read_dir(pasta)?
        .map(|entry| entry.map(|e| e.file_name().to_string_lossy().into_owned()))
        .collect::<std::io::Result<Vec<_>>>()?;
    nomes.sort();
    Ok(nomes)
}

/// Acha, pela listagem da pasta e pelas cópias autenticadas, o destino que
/// este espelho oferece (RF16). Nunca segue um marcador e nunca usa a senha
/// anterior: da regra do V1 recebe só o sim ou não de
/// [`senha_nova_desde_a_ultima_troca`].
pub fn discover(
    pasta: &Path,
    raiz: &str,
    senha: &str,
    senha_nova_desde_a_ultima_troca: bool,
    selecao: &Selecao<'_>,
) -> Descoberta {
    descobrir(
        pasta,
        raiz,
        senha,
        &|| senha_nova_desde_a_ultima_troca,
        selecao,
        &mut Lidos::new(),
    )
}

/// O que a descoberta abriu, por caminho: a troca usa sem abrir de novo.
pub type Lidos = std::collections::BTreeMap<PathBuf, Result<Option<Found>>>;

/// [`discover`] para a troca: a regra do V1 só pergunta `senha_nova` (que lê
/// a guarda) quando um destino acima do piso aparece, e cada arquivo aberto
/// fica em `lidos`.
pub(crate) fn descobrir(
    pasta: &Path,
    raiz: &str,
    senha: &str,
    senha_nova: &dyn Fn() -> bool,
    selecao: &Selecao<'_>,
    lidos: &mut Lidos,
) -> Descoberta {
    let resposta = std::cell::OnceCell::new();
    let senha_nova = || *resposta.get_or_init(senha_nova);
    let nomes = match nomes_da_pasta(pasta) {
        Ok(nomes) => nomes,
        Err(error) => {
            return Descoberta::EspelhoFora(format!(
                "A pasta {} não pôde ser listada: {error}.",
                pasta.display()
            ))
        }
    };
    let antigos = [
        format!("{raiz}.ponte"),
        format!("{raiz}{NINE_SUFFIX}.ponte"),
    ];
    let mut listagem = Listagem::default();
    for nome in nomes {
        let caminho = pasta.join(&nome);
        match destination_of(raiz, &nome) {
            NomeDeDestino::ForaDoNumero => listagem.fora_do_numero.push(nome),
            // Um nome antigo só interessa aqui pelo marcador autenticado; um
            // que não abre nunca para nada.
            NomeDeDestino::Outro => {
                if antigos.iter().any(|a| a.eq_ignore_ascii_case(&nome)) {
                    let lido = abrir(&caminho, senha);
                    if let Ok(Some(Found::Moved { header, moved_to })) = &lido {
                        listagem.anunciar(raiz, header, moved_to, selecao);
                    }
                    lidos.insert(caminho, lido);
                }
            }
            NomeDeDestino::Destino(destino) => {
                let pista = read_hint(&caminho);
                let mais_novo = pista
                    .as_ref()
                    .is_some_and(|p| p.format > NEWEST_FORMAT || p.level > NIVEL_DESTINO);
                let situacao = if mais_novo {
                    Situacao::MaisNovo
                } else {
                    let lido = abrir(&caminho, senha);
                    let situacao = match &lido {
                        Ok(Some(Found::Copy(copia))) => {
                            situacao_da_copia(destino, copia, &senha_nova, selecao)
                        }
                        Ok(Some(Found::Moved { header, moved_to })) => {
                            if selecao.linhagem.is_some_and(|l| l != header.lineage) {
                                Situacao::OutraLinhagem
                            } else {
                                listagem.anunciar(raiz, header, moved_to, selecao);
                                Situacao::Marcador
                            }
                        }
                        Ok(None) | Err(_) => Situacao::NaoAbre,
                    };
                    lidos.insert(caminho.clone(), lido);
                    situacao
                };
                listagem.arquivos.push(Arquivo {
                    destino,
                    caminho,
                    situacao,
                    pista,
                });
            }
        }
    }
    listagem.arquivos.sort_by_key(|a| a.destino);
    let elegiveis: Vec<(u32, &str)> = listagem
        .arquivos
        .iter()
        .filter_map(|a| match &a.situacao {
            Situacao::Copia(header) => Some((a.destino, header.lineage.as_str())),
            _ => None,
        })
        .collect();
    // Sem linhagem escolhida, duas não se decidem pelo número.
    let uma_so = elegiveis.windows(2).all(|par| par[0].1 == par[1].1);
    let oferecido = elegiveis.last().filter(|_| uma_so).map(|(k, _)| *k);
    listagem.oferecido = oferecido;
    Descoberta::Listada(listagem)
}

/// O que é uma cópia autenticada achada no nome do destino `destino`.
fn situacao_da_copia(
    destino: u32,
    copia: &Copy,
    senha_nova: &dyn Fn() -> bool,
    selecao: &Selecao<'_>,
) -> Situacao {
    let header = &copia.header;
    let no_contrato = header.format == FORMAT_9
        && header.level == NIVEL_DESTINO
        && contract(header.format, header.level).is_some_and(|c| {
            header.schema_version == c.cabecalho
                && copia.payload.snapshot.schema_version <= c.conteudo
        });
    if selecao.linhagem.is_some_and(|l| l != header.lineage) {
        Situacao::OutraLinhagem
    } else if header.destino != destino {
        Situacao::ForaDoLugar
    } else if !header.em_preparo.is_empty() {
        Situacao::EmPreparo
    } else if !no_contrato {
        Situacao::ForaDoContrato
    } else if destino < selecao.piso.destino {
        Situacao::Anterior
    } else if destino > selecao.piso.destino.max(PRIMEIRO_DESTINO) && !senha_nova() {
        Situacao::SemSenhaNova
    } else {
        Situacao::Copia(Box::new(header.clone()))
    }
}

/// Se este aparelho recebeu senha nova depois da última troca concluída
/// (V1). Quem diz é a guarda, regravada a cada troca: se a senha atual a
/// abre, não recebeu. Sem guarda a regra não se aplica (sim). Uma guarda que
/// não se lê não prova nada (não).
pub fn senha_nova_desde_a_ultima_troca(guarda: Option<&Path>, senha: &str) -> bool {
    let Some(guarda) = guarda else {
        return true;
    };
    match std::fs::symlink_metadata(guarda) {
        Err(error) => error.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => abrir(guarda, senha).is_err_and(|error| error.is::<SealRefused>()),
    }
}

/// O nome `stem` sem o sufixo de destino, e o destino que o sufixo diz.
fn sem_sufixo(stem: &str) -> Option<(&str, u32)> {
    let baixo = stem.to_ascii_lowercase();
    if baixo.ends_with(NINE_SUFFIX) {
        return Some((&stem[..stem.len() - NINE_SUFFIX.len()], 2));
    }
    let candidata = &stem[..baixo.rfind("-g")?];
    match destination_of(candidata, &format!("{stem}.ponte")) {
        NomeDeDestino::Destino(destino) => Some((candidata, destino)),
        _ => None,
    }
}

/// O nome de `path` sem sufixo de destino, sem prova nenhuma: só para uma
/// mensagem (o celular, que não lista a pasta).
pub fn bare_root(path: &Path) -> String {
    let stem = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    match sem_sufixo(&stem) {
        Some((raiz, _)) => raiz.to_owned(),
        None => stem,
    }
}

/// A raiz dos nomes da pasta do arquivo configurado: o nome dele, sem o
/// sufixo de destino só quando o conteúdo prova que é um (§1.2). Sem prova,
/// o nome inteiro.
pub fn raiz(configurado: &Path, senha: &str) -> String {
    let stem = configurado
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let Some((candidata, destino)) = sem_sufixo(&stem) else {
        return stem;
    };
    let provada = match abrir(configurado, senha) {
        Ok(Some(Found::Copy(copia))) => {
            copia.header.em_preparo.is_empty() && destino_da_copia(&copia.header) == destino
        }
        Ok(Some(Found::Moved { header, moved_to })) => {
            header.destino >= PRIMEIRO_DESTINO
                && moved_to.eq_ignore_ascii_case(&destination_name(candidata, header.destino))
        }
        Ok(None) => false,
        // Não abre: a pista só propõe; vale a cópia que ela indica.
        Err(_) => read_hint(configurado).is_some_and(|pista| {
            let NomeDeDestino::Destino(apontado) = destination_of(candidata, &pista.points_to)
            else {
                return false;
            };
            let alvo = configurado.with_file_name(&pista.points_to);
            bare_ponte_name(&pista.points_to)
                && matches!(abrir(&alvo, senha), Ok(Some(Found::Copy(copia)))
                    if copia.header.lineage == pista.lineage
                        && copia.header.destino == apontado
                        && copia.header.em_preparo.is_empty())
        }),
    };
    if provada {
        candidata.to_owned()
    } else {
        stem
    }
}

/// O piso depois de uma passagem, pelo que os espelhos oferecem (emenda 2a,
/// caso a, com o V1). Só uma cópia oferecida o sobe: nunca um marcador, uma
/// pista, um espelho fora ou o que a regra do V1 recusou.
pub fn piso_apos(piso: Floor, achados: &[Descoberta]) -> Floor {
    let mut novo = piso;
    for achado in achados {
        let Descoberta::Listada(listagem) = achado else {
            continue;
        };
        for arquivo in &listagem.arquivos {
            if let Situacao::Copia(header) = &arquivo.situacao {
                if listagem.oferecido == Some(arquivo.destino) {
                    novo = novo.raised_by(Floor {
                        format: header.format,
                        level: header.level,
                        destino: header.destino,
                    });
                }
            }
        }
    }
    novo
}

/// Grava, só nos testes, um arquivo de qualquer nível e destino: cópia
/// (`points_to` vazio) ou marcador.
#[cfg(test)]
#[allow(clippy::too_many_arguments)]
pub(crate) fn write_for_test(
    path: &Path,
    password: &str,
    request: &WriteRequest<'_>,
    level: u32,
    destino: u32,
    em_preparo: &str,
    points_to: &str,
) -> Header {
    let body = if points_to.is_empty() {
        let mut snapshot = crate::intranet::CabinetSnapshot {
            schema_version: if level >= NIVEL_DESTINO {
                SCHEMA_VERSION
            } else {
                FOLDER_CONTENT_SCHEMA
            },
            ..Default::default()
        };
        snapshot.ident_epoch = "epoca-de-teste".into();
        pack(
            &Payload {
                snapshot,
                applied: Vec::new(),
                journal: Vec::new(),
                refs_since: None,
            },
            &Blobs::default(),
        )
        .unwrap()
    } else {
        stub_body(points_to).unwrap()
    };
    write_shaped(
        path,
        password,
        request,
        body,
        &Shape {
            format: FORMAT_9,
            level,
            points_to,
            destino,
            em_preparo,
        },
        "2026-01-01T00:00:00Z",
        None,
    )
    .unwrap()
}
