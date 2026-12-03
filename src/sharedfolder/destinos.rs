//! O contrato de entrada, a descoberta do destino de uma pasta e a regra do
//! piso (desenho do fechamento §1.2, §1.4 e §1.7, etapa N3b1): funções puras
//! sobre a pasta. Nada aqui grava.
use super::*;
use crate::formatfloor::Floor;

/// O nível das cópias que moram em `<raiz>-g<N>.ponte`.
pub const NIVEL_DESTINO: u32 = 3;

/// O que o contrato manda para um par (formato, nível).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Contrato {
    pub cabecalho: i64,
    pub conteudo: i64,
}

pub fn contract(_format: u32, _level: u32) -> Option<Contrato> {
    None
}

/// O que o cabeçalho em claro diz, sem autenticar nada.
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

pub fn read_hint(_path: &Path) -> Option<Pista> {
    None
}

/// Como um `<raiz>-g<k>.ponte` foi achado.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Situacao {
    /// Cópia autenticada que pode ser a do destino atual.
    Copia(Header),
    NaoAbre,
    /// Acima do piso e sem senha nova desde a última troca (V1).
    SemSenhaNova,
    EmPreparo,
    Marcador,
    ForaDoLugar,
    OutraLinhagem,
    /// Abaixo do destino do piso.
    Anterior,
    ForaDoContrato,
    MaisNovo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arquivo {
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

    pub fn com(&self, situacao: &Situacao) -> Vec<u32> {
        self.arquivos
            .iter()
            .filter(|a| a.situacao == *situacao)
            .map(|a| a.destino)
            .collect()
    }

    /// O destino anunciado que ainda não chegou a este computador.
    pub fn ainda_nao_chegou(&self) -> Option<u32> {
        None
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

pub fn discover(
    _pasta: &Path,
    _raiz: &str,
    _senha: &str,
    _senha_nova_desde_a_ultima_troca: bool,
    _selecao: &Selecao<'_>,
) -> Descoberta {
    Descoberta::Listada(Listagem::default())
}

pub fn senha_nova_desde_a_ultima_troca(_guarda: Option<&Path>, _senha: &str) -> bool {
    false
}

pub fn raiz(configurado: &Path, _senha: &str) -> String {
    configurado
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// O piso depois de uma passagem (emenda 2a, caso a).
pub fn piso_apos(piso: Floor, _achados: &[Descoberta]) -> Floor {
    piso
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
            schema_version: if level >= NIVEL_DESTINO { 23 } else { 21 },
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
        let json = serde_json::to_vec(&StubBody {
            moved_to: points_to.to_owned(),
        })
        .unwrap();
        let mut body = vec![CONTAINER_VERSION];
        put_u64(&mut body, json.len() as u64);
        body.extend_from_slice(&json);
        put_u64(&mut body, 0);
        put_u64(&mut body, 0);
        body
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
