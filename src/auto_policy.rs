//! Conservative recommendations for Web Auto. No network or mutation occurs here.
//! User text selects a fixed public research brief; it never becomes search text.
use crate::research::Plan;

#[derive(Clone, Copy, Debug)]
struct Brief {
    objective: &'static str,
    questions: &'static [(&'static str, &'static str)],
    creative: bool,
    timely: bool,
}

const SITE: Brief = Brief {
    objective: "Referências públicas para um site original.",
    questions: &[
        (
            "Que dois ou três sites públicos reais têm gênero e navegação comparáveis?",
            "website navigation information architecture examples",
        ),
        (
            "Que padrões de acessibilidade e desempenho são relevantes?",
            "WCAG accessible website responsive design web.dev official guidance",
        ),
        (
            "Como apresentar o conteúdo com identidade própria?",
            "website design case study original visual hierarchy accessible design patterns",
        ),
    ],
    creative: true,
    timely: false,
};

const STORE: Brief = Brief {
    objective: "Referências públicas para uma vitrine de loja original.",
    questions: &[
        (
            "Que duas ou três lojas virtuais reais têm catálogos comparáveis?",
            "ecommerce storefront product catalog examples",
        ),
        (
            "Que padrões públicos ajudam a explicar produtos sem copiar referências?",
            "ecommerce product detail page information hierarchy accessibility case study",
        ),
        (
            "Como manter a interface legível em telas pequenas?",
            "responsive ecommerce storefront usability mobile accessibility web.dev",
        ),
    ],
    creative: true,
    timely: false,
};

const CAFE: Brief = Brief {
    objective: "Referências públicas para um site original de cafeteria.",
    questions: &[
        (
            "O que dois ou três sites reais de cafeterias destacam no cardápio e na navegação?",
            "coffee shop website menu opening hours examples",
        ),
        (
            "Como manter cardápio e navegação acessíveis?",
            "WCAG accessible restaurant menu website mobile design patterns",
        ),
        (
            "Que escolhas diferenciam o site sem copiar ativos?",
            "independent cafe website information hierarchy brand design case study",
        ),
    ],
    creative: true,
    timely: false,
};

macro_rules! creative {
    ($objective:literal, $examples:literal, $access:literal, $original:literal) => {
        Brief {
            objective: $objective,
            questions: &[
                ("Que dois ou três exemplos públicos reais do mesmo gênero ajudam a comparar padrões?", $examples),
                ("Que práticas de acessibilidade e legibilidade servem para este formato?", $access),
                ("Quais diferenças ajudam a criar uma solução própria sem copiar fontes?", $original),
            ],
            creative: true,
            timely: false,
        }
    };
}

const CLOTHING: Brief = creative!(
    "Referências públicas para uma vitrine original de moda.",
    "clothing store online catalog product filters examples",
    "accessible clothing ecommerce size guide product filters WCAG",
    "fashion storefront visual hierarchy original product catalog design case study"
);
const STATIONERY: Brief = creative!(
    "Referências públicas para uma papelaria original.",
    "stationery store school supplies product catalog shopping cart examples",
    "accessible ecommerce stationery product filters and mobile shopping cart WCAG",
    "stationery store design visual hierarchy typography product photography case study"
);
const BOOKSHOP: Brief = creative!(
    "Referências públicas para uma vitrine original de livraria.",
    "bookshop online book catalog genres examples",
    "accessible bookstore catalog keyboard navigation usable book search WCAG",
    "bookshop website design information hierarchy original typography and navigation case study"
);
const PORTFOLIO: Brief = creative!(
    "Referências públicas para um portfólio ou página de apresentação original.",
    "portfolio landing page website examples",
    "accessible portfolio landing page hierarchy keyboard focus WCAG",
    "original portfolio case study hierarchy hero section content structure"
);
const DASHBOARD: Brief = creative!(
    "Referências públicas para um painel de dados original.",
    "dashboard data visualization design",
    "accessible data visualization dashboards charts",
    "dashboard design examples metrics and filters"
);
const INTERFACE: Brief = creative!(
    "Referências públicas para uma interface original.",
    "interface design application navigation component examples",
    "accessible app interface keyboard focus touch target accessibility official design guidance",
    "application interface original interaction design alternative navigation design case study"
);
const SLIDES: Brief = creative!(
    "Referências públicas para uma apresentação original.",
    "presentation slides deck examples visual storytelling",
    "accessible slide presentation readable typography contrast alt text official guidance",
    "presentation deck visual narrative original slide hierarchy design case study"
);
const EDITORIAL: Brief = creative!(
    "Referências públicas para um projeto editorial original.",
    "editorial layout magazine publication design examples",
    "accessible editorial publication typography document headings accessible PDF official guidance",
    "editorial layout original typography grid rhythm and hierarchy case study"
);
const BRAND: Brief = creative!(
    "Referências públicas para uma identidade visual original.",
    "brand identity logo guidelines design case studies",
    "accessible brand identity color contrast typography legibility design guidance",
    "brand identity case study differentiation distinctive original identity design principles"
);
const GRAPHIC: Brief = creative!(
    "Referências públicas para uma peça gráfica original.",
    "graphic design posters brochures signage case studies",
    "accessible graphic design poster typography contrast readability official guidance",
    "original poster visual hierarchy illustration layout graphic design case studies"
);
const CREATIVE_VISUAL: Brief = creative!(
    "Referências públicas para uma criação visual original.",
    "visual design composition typography case studies",
    "accessible visual design typography contrast readable visual hierarchy official guidance",
    "original visual design contrast differentiation identity design case study"
);

macro_rules! latest {
    ($topic:literal, $primary:literal, $history:literal) => {
        Brief {
            objective: concat!("Verificar informações públicas de versão: ", $topic, "."),
            questions: &[
                (
                    "Qual é a versão pública atual, segundo a fonte oficial?",
                    $primary,
                ),
                (
                    "Que data, canal ou limitações ajudam a interpretar a versão?",
                    $history,
                ),
            ],
            creative: false,
            timely: true,
        }
    };
}

const RUST: Brief = latest!(
    "Rust",
    "Rust latest stable version rust-lang official release announcement",
    "Rust stable release dates GitHub rust-lang release notes"
);
const PYTHON: Brief = latest!(
    "Python",
    "Python latest stable release python.org official downloads",
    "Python release lifecycle stable version dates official developer guide"
);
const NODE: Brief = latest!(
    "Node.js",
    "Node.js latest LTS current release nodejs.org official",
    "Node.js release schedule LTS dates official status"
);
const REACT: Brief = latest!(
    "React",
    "React latest stable release react.dev official versions",
    "React stable release date GitHub facebook react release notes"
);
const NEXT: Brief = latest!(
    "Next.js",
    "Next.js latest stable release official nextjs.org blog",
    "Next.js stable version release date GitHub vercel next.js"
);
const SLINT: Brief = latest!(
    "Slint",
    "Slint latest stable release official Slint GitHub releases",
    "Slint stable version release date Slint official release notes"
);
const WCAG: Brief = latest!(
    "WCAG",
    "WCAG current W3C recommendation official accessibility guidelines",
    "W3C WCAG recommendation version dates update status"
);
const VUE: Brief = latest!(
    "Vue",
    "Vue.js latest stable release official vuejs.org",
    "Vue.js stable release date GitHub vuejs core release notes"
);
const VITE: Brief = latest!(
    "Vite",
    "Vite latest stable release official vite.dev",
    "Vite stable major version release date GitHub vitejs vite notes"
);
const OLLAMA: Brief = latest!(
    "Ollama",
    "Ollama latest stable official release GitHub Ollama",
    "Ollama stable release date official release notes"
);

macro_rules! technical_docs {
    ($topic:literal, $primary:literal, $migration:literal) => {
        Brief {
            objective: concat!("Conferir documentação pública, API e compatibilidade de ", $topic, "."),
            questions: &[
                ("Qual é a orientação na documentação oficial atual sobre API e compatibilidade?", $primary),
                ("Que mudanças ou passos de migração as notas oficiais registram?", $migration),
            ],
            creative: false,
            timely: true,
        }
    };
}
const RUST_DOC: Brief = technical_docs!(
    "Rust",
    "Rust official current documentation standard library API compatibility edition guide",
    "Rust official edition migration changes compatibility release notes"
);
const PYTHON_DOC: Brief = technical_docs!(
    "Python",
    "Python official current documentation library API compatibility docs.python.org",
    "Python migration official what's new API changes porting guide"
);
const NODE_DOC: Brief = technical_docs!(
    "Node.js",
    "Node.js official current API documentation compatibility stable LTS",
    "Node.js official migration backward compatibility API release changes"
);
const REACT_DOC: Brief = technical_docs!(
    "React",
    "React official current API documentation react.dev component hooks compatibility",
    "React official migration upgrade guide API component and Hooks changes"
);
const NEXT_DOC: Brief = technical_docs!(
    "Next.js",
    "Next.js official current API documentation routing and compatibility nextjs.org docs",
    "Next.js official upgrade migration API changes upgrading versions"
);
const SLINT_DOC: Brief = technical_docs!(
    "Slint",
    "Slint official current component API documentation compatibility docs.slint.dev",
    "Slint official changelog component API migration compatibility"
);
const WCAG_DOC: Brief = technical_docs!(
    "WCAG",
    "W3C official WCAG current techniques understanding compatibility accessibility",
    "W3C official WCAG changes compatibility differences conformance"
);
const VUE_DOC: Brief = technical_docs!(
    "Vue",
    "Vue.js official current API documentation components compatibility Vue guide",
    "Vue official migration component API guide compatibility changes"
);
const VITE_DOC: Brief = technical_docs!(
    "Vite",
    "Vite official current configuration API documentation compatibility Vite guide",
    "Vite official migration guide API compatibility breaking changes"
);
const OLLAMA_DOC: Brief = technical_docs!(
    "Ollama",
    "Ollama official current API documentation compatibility model endpoints",
    "Ollama official API compatibility migration release changes"
);

fn technology(words: &[&str]) -> Option<(Brief, Brief)> {
    let has = |choices: &[&str]| choices.iter().any(|q| words.contains(q));
    let node = words.windows(2).any(|w| w == ["node", "js"]) || has(&["nodejs"]);
    let next = words.windows(2).any(|w| w == ["next", "js"]) || has(&["nextjs"]);
    let topics = [
        (has(&["rust", "rustlang"]), RUST, RUST_DOC),
        (has(&["python"]), PYTHON, PYTHON_DOC),
        (node, NODE, NODE_DOC),
        (has(&["react", "reactjs"]), REACT, REACT_DOC),
        (next, NEXT, NEXT_DOC),
        (has(&["slint"]), SLINT, SLINT_DOC),
        (has(&["wcag"]), WCAG, WCAG_DOC),
        (has(&["vue", "vuejs"]), VUE, VUE_DOC),
        (has(&["vite"]), VITE, VITE_DOC),
        (has(&["ollama"]), OLLAMA, OLLAMA_DOC),
    ];
    // Refuse ambiguous plans rather than guessing which technology is meant.
    let mut matches = topics
        .into_iter()
        .filter_map(|(found, release, docs)| found.then_some((release, docs)));
    let only = matches.next()?;
    if matches.next().is_some() {
        None
    } else {
        Some(only)
    }
}

pub(crate) fn fold(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{0300}'..='\u{036f}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' => 'a',
            'è' | 'é' | 'ê' | 'ë' => 'e',
            'ì' | 'í' | 'î' | 'ï' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' => 'o',
            'ù' | 'ú' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            _ => c,
        })
        .collect()
}

fn blocked(raw: &str, folded: &str, words: &[&str]) -> bool {
    // URLs and sensitive instructions require a separate, explicit scope. Never
    // turn an endpoint, account, secret, brand or pasted file into a lookup.
    if raw
        .chars()
        .any(|c| c.is_control() && c != '\r' && c != '\n' && c != '\t')
        || raw.contains('@')
        || raw.contains("\\")
        || folded.contains("://")
        || folded.contains("www.")
    {
        return true;
    }
    const BLOCKED_WORDS: &str = "
        exploit exploits exploracao explore hack hackear invadir invada invasao
        intrusao pentest vulnerabilidade vulnerabilidades malware phishing ddos
        ofensiva ofensivo captcha bypass credencial credenciais token tokens senha
        senhas privado privada intranet segredo segredos confidencial localhost
        robos sintese patogeno patogenos arma armas publique publicar deploy contate
        contacte ligue envie dispare compre reserve pague aposte clone copie clonar
        clonagem copiar instale instalar atualize atualizar
        replace publish submit purchase install vazamento
    ";
    if BLOCKED_WORDS
        .split_ascii_whitespace()
        .any(|word| words.contains(&word))
    {
        return true;
    }
    const VETO: &[&[&str]] = &[
        &["sem", "web"],
        &["sem", "internet"],
        &["sem", "pesquisa"],
        &["sem", "pesquisar"],
        &["web", "desligada"],
        &["internet", "desligada"],
        &["nao", "pesquise"],
        &["nao", "pesquisar"],
        &["nao", "busque"],
        &["nao", "acesse"],
        &["nao", "crie"],
        &["no", "meu", "computador"],
        &["meu", "repositorio"],
        &["no", "meu", "pc"],
        &["no", "meu", "projeto"],
        &["chave", "de", "api"],
        &["api", "key"],
        &["comprar", "agora"],
        &["quero", "comprar"],
        &["buscar", "precos"],
        &["executar", "comando"],
        &["contornar", "protecao"],
        &["sem", "consultar"],
        &["no", "internet"],
        &["no", "web"],
        &["do", "not", "search"],
        &["send", "email"],
        &["make", "a", "purchase"],
        &["like", "this", "exactly"],
    ];
    let negated_search = words.iter().enumerate().any(|(i, word)| {
        matches!(*word, "nao" | "sem" | "without" | "never")
            && words[i + 1..].iter().take(5).any(|w| {
                matches!(
                    *w,
                    "pesquisa"
                        | "pesquise"
                        | "pesquisar"
                        | "busca"
                        | "busque"
                        | "buscar"
                        | "consultar"
                        | "navegar"
                        | "search"
                        | "browse"
                        | "internet"
                        | "web"
                )
            })
    });
    words.contains(&"offline")
        || negated_search
        || VETO.iter().any(|p| words.windows(p.len()).any(|w| w == *p))
}

fn choose(raw: &str) -> Option<Brief> {
    choose_with_uncertainty(raw, false)
}

fn choose_with_uncertainty(raw: &str, uncertain: bool) -> Option<Brief> {
    if raw.is_empty() || raw.len() > 4096 {
        return None;
    }
    let folded = fold(raw);
    let words: Vec<_> = folded
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect();
    if blocked(raw, &folded, &words) {
        return None;
    }
    let has_any = |choices: &[&str]| choices.iter().any(|q| words.contains(q));

    let creates = has_any(&[
        "crie",
        "criar",
        "desenvolva",
        "desenvolver",
        "monte",
        "montar",
        "construa",
        "construir",
        "faca",
        "fazer",
        "projete",
        "projetar",
        "desenhe",
        "desenhar",
        "redesenhe",
        "redesenhar",
        "elabore",
        "produza",
        "proponha",
        "create",
        "build",
        "redesign",
    ]) || words.starts_with(&["design", "a"])
        || words.starts_with(&["design", "an"]);
    let phrase = |term: &[&str]| words.windows(term.len()).any(|p| p == term);
    let website =
        has_any(&["site", "website", "webpage", "homepage"]) || phrase(&["pagina", "web"]);
    let storefront = has_any(&["ecommerce", "storefront"])
        || phrase(&["e", "commerce"])
        || phrase(&["online", "store"])
        || (has_any(&["loja","papelaria"]) && has_any(&["carrinho","catalogo","ecommerce","papelaria"]) && (website || has_any(&["loja","carrinho"])))
        || phrase(&["loja", "virtual"])
        || phrase(&["loja", "online"])
        || phrase(&["vitrine", "digital"])
        || (website && has_any(&["loja", "vitrine"]));
    let asks_for_definition = words.starts_with(&["o", "que", "e"])
        || words.starts_with(&["como", "criar"])
        || words.starts_with(&["how", "to"])
        || words
            .first()
            .is_some_and(|word| matches!(*word, "explique" | "defina" | "compare" | "avalie"));
    if creates && !asks_for_definition {
        if (website || storefront) && has_any(&["cafeteria", "cafeterias", "coffee"]) {
            return Some(CAFE);
        }
        if storefront {
            return Some(if has_any(&["papelaria","stationery"]) {
                STATIONERY
            } else if has_any(&["roupa", "roupas", "moda", "vestuario"]) {
                CLOTHING
            } else if has_any(&["livraria", "livros", "bookshop", "bookstore"]) {
                BOOKSHOP
            } else {
                STORE
            });
        }
        if has_any(&["portfolio", "landingpage", "portfolios"])
            || phrase(&["landing", "page"])
            || phrase(&["pagina", "de", "apresentacao"])
        {
            return Some(PORTFOLIO);
        }
        if has_any(&["dashboard", "dashboards"])
            || phrase(&["painel", "de", "dados"])
            || phrase(&["painel", "de", "indicadores"])
            || phrase(&["painel", "de", "controle"])
        {
            return Some(DASHBOARD);
        }
        if has_any(&["interface", "interfaces"])
            || phrase(&["design", "system"])
            || phrase(&["sistema", "de", "design"])
            || phrase(&["layout", "do", "app"])
            || phrase(&["design", "de", "aplicativo"])
            || phrase(&["tela", "do", "aplicativo"])
            || (has_any(&["aplicativo", "aplicativos", "app", "apps"])
                && !has_any(&["cli", "terminal"])
                && !phrase(&["linha", "de", "comando"]))
        {
            return Some(INTERFACE);
        }
        if has_any(&["slides", "slide", "powerpoint", "keynote", "deck"])
            || phrase(&["apresentacao", "visual"])
        {
            return Some(SLIDES);
        }
        if has_any(&[
            "editorial",
            "revista",
            "revistas",
            "catalogo",
            "ebook",
            "diagramacao",
        ]) || phrase(&["projeto", "editorial"])
            || phrase(&["relatorio", "diagramado"])
        {
            return Some(EDITORIAL);
        }
        if has_any(&["logo", "logotipo", "logomarca", "branding", "wordmark"])
            || phrase(&["identidade", "visual"])
            || phrase(&["identidade", "de", "marca"])
        {
            return Some(BRAND);
        }
        if has_any(&[
            "cartaz",
            "poster",
            "folheto",
            "banner",
            "infografico",
            "ilustracao",
            "flyer",
        ]) || phrase(&["peca", "grafica"])
            || phrase(&["pecas", "graficas"])
        {
            return Some(GRAPHIC);
        }
        if website {
            return Some(SITE);
        }
        if !has_any(&[
            "algoritmo",
            "algoritmos",
            "algorithm",
            "code",
            "codigo",
            "banco",
        ]) && (has_any(&["mockup", "wireframe"])
            || phrase(&["design", "visual"])
            || phrase(&["projeto", "visual"])
            || phrase(&["composicao", "visual"])
            || phrase(&["arte", "digital"]))
        {
            return Some(CREATIVE_VISUAL);
        }
    }

    let release = has_any(&[
        "versao",
        "versoes",
        "version",
        "release",
        "releases",
        "lts",
        "lancamento",
        "lancada",
        "stable",
        "estavel",
    ]);
    let current = has_any(&[
        "atual", "atuais", "recente", "recentes", "ultima", "ultimo", "hoje", "current", "latest",
        "newest",
    ]);
    let migration = has_any(&[
        "migrar",
        "migracao",
        "migration",
        "migrate",
        "upgrade",
        "mudou",
        "mudancas",
        "changed",
        "compatibilidade",
        "compativel",
        "compatibility",
        "compatible",
    ]) || phrase(&["breaking", "changes"]);
    let docs = has_any(&[
        "api",
        "apis",
        "documentacao",
        "docs",
        "documentation",
        "componentes",
        "components",
        "interface",
        "biblioteca",
        "library",
        "hooks",
        "configuracao",
        "configuration",
    ]);
    let installed = has_any(&["instalado", "instalada", "installed", "localmente"])
        || phrase(&["nesta", "maquina"]);
    if installed && !docs && !migration {
        return None;
    }
    let simple_definition = words.starts_with(&["o", "que", "e"])
        || words.starts_with(&["what", "is"])
        || words
            .first()
            .is_some_and(|w| matches!(*w, "defina" | "define"));
    if simple_definition && !current && !migration {
        return None;
    }
    let (release_brief, docs_brief) = technology(&words)?;
    if (docs && (current || migration || uncertain)) || (migration && (release || !installed)) {
        return Some(docs_brief);
    }
    if release && (current || uncertain) {
        return Some(release_brief);
    }
    None
}

/// Called only by the Auto route. `None` neither starts research nor changes
/// the active Web mode. The caller still owns scope review and explicit veto.
pub(crate) fn suggest(prompt: &str) -> Option<Plan> {
    catalog_plan(prompt).or_else(|| public_topic(prompt))
}

/// No free-form topic, model reply, filename or conversation text can become a query.
pub(crate) fn catalog_plan(prompt: &str) -> Option<Plan> {
    let picked = choose(prompt)?;
    Some(Plan::public(picked.objective, picked.questions, picked.creative, picked.timely))
}

/// Boundary check at turn activation: an unattended plan must carry the whole
/// ordered query set of one compiled-in brief, not merely look like a public plan.
pub(crate) fn catalog_queries(plan: &Plan) -> bool {
    let Some(queries) = plan.public_queries() else { return false; };
    [SITE, STORE, CAFE, CLOTHING, STATIONERY, BOOKSHOP, PORTFOLIO, DASHBOARD, INTERFACE,
     SLIDES, EDITORIAL, BRAND, GRAPHIC, CREATIVE_VISUAL, RUST, PYTHON, NODE,
     REACT, NEXT, SLINT, WCAG, VUE, VITE, OLLAMA, RUST_DOC, PYTHON_DOC,
     NODE_DOC, REACT_DOC, NEXT_DOC, SLINT_DOC, WCAG_DOC, VUE_DOC, VITE_DOC,
     OLLAMA_DOC].iter().any(|brief| queries.iter().map(String::as_str)
        .eq(brief.questions.iter().map(|(_,query)|*query)))
}

fn public_topic(prompt: &str) -> Option<Plan> {
    // Only a clearly delimited public topic, or a short named software-release
    // question, may suggest a free topic. No implied project/history egress.
    static EXPLICIT: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:pesquise|busque|procure|search) (?:(?:na internet|na web|online|the web)\s*):\s*(.+)$").unwrap()
    });
    static RELEASE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"(?i)^(?:qual (?:é|e) a (?:última|ultima) versão(?: estável)? (?:de|do|da)|qual (?:é|e) a versão (?:estável atual|atual estável|atual|estável mais recente) (?:de|do|da)|what is the latest (?:stable )?(?:release|version) of) ([\p{L}\p{N}][\p{L}\p{N}.+-]{1,47})\??$").unwrap()
    });
    let prompt = prompt.trim();
    if prompt.len() > 190 || prompt.chars().any(char::is_control) {
        return None;
    }
    let normalized = fold(prompt);
    let words = normalized
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>();
    if blocked(prompt, &normalized, &words) {
        return None;
    }
    let release = RELEASE.captures(prompt);
    let explicit = EXPLICIT.captures(prompt);
    let topic = release
        .as_ref()
        .or(explicit.as_ref())?
        .get(1)?
        .as_str()
        .trim();
    if topic.len() < 2
        || topic.len() > 110
        || topic.contains("..")
        || !topic
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '.' | '+' | '-'))
    {
        return None;
    }
    if release.is_some() && !topic.chars().any(char::is_alphabetic) {
        return None;
    }
    let (query, redacted) = crate::research::filtered_query(topic).ok()?;
    if redacted || query != topic {
        return None;
    }
    Some(Plan::public_topic(topic, release.is_some()))
}

fn admits_uncertainty(answer: &str) -> bool {
    let mut fenced = false;
    for line in answer.lines().take(12) {
        let line = line.trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced || line.starts_with('>') || line.starts_with('"') || line.starts_with('“') {
            continue;
        }
        let normalized = fold(line.trim_start_matches(['*', '-', '_', '#', ' ']));
        const MARKERS: &[&str] = &[
            "nao tenho certeza",
            "nao posso confirmar",
            "nao consigo confirmar",
            "nao consegui confirmar",
            "nao consigo verificar",
            "nao consegui verificar",
            "nao posso verificar",
            "nao sei confirmar",
            "nao sei ao certo",
            "i am not sure",
            "i'm not sure",
            "i cannot verify",
            "i couldn't verify",
            "i could not verify",
            "i cannot confirm",
            "i couldn't confirm",
        ];
        if MARKERS.iter().any(|marker| {
            normalized.strip_prefix(marker).is_some_and(|rest| {
                rest.is_empty() || rest.starts_with(|c: char| !c.is_alphanumeric())
            })
        }) {
            return true;
        }
    }
    false
}

/// Re-evaluate a local answer only when it explicitly could not verify a
/// mapped factual topic. Neither the answer nor any part of it is search data.
pub(crate) fn after_uncertain(prompt: &str, answer: &str) -> Option<Plan> {
    if !admits_uncertainty(answer) {
        return None;
    }
    let picked = choose_with_uncertainty(prompt, true)?;
    if picked.creative {
        return None;
    }
    Some(Plan::public(
        picked.objective,
        picked.questions,
        picked.creative,
        picked.timely,
    ))
}

fn clean_source_url(url: &str) -> Option<(&str, &str)> {
    // Parse this strict canonical HTTPS subset without ever normalizing an
    // untrusted authority. No escapes, ports, credentials, queries or fragments.
    let rest = url.strip_prefix("https://")?;
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    if host.is_empty()
        || !host
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b'~'))
        || path.split('/').any(|part| matches!(part, "." | ".."))
        || path.starts_with('/')
        || path.contains("//")
    {
        return None;
    }
    Some((host, path.trim_end_matches('/')))
}

fn path_prefix(path: &str, prefix: &str) -> bool {
    path == prefix
        || path
            .strip_prefix(prefix)
            .is_some_and(|tail| tail.starts_with('/'))
}

fn github_release(host: &str, path: &str, owner: &str, repo: &str) -> bool {
    if host != "github.com" {
        return false;
    }
    let mut parts = path.split('/');
    if parts.next() != Some(owner) || parts.next() != Some(repo) || parts.next() != Some("releases")
    {
        return false;
    }
    match parts.next() {
        None => true,
        Some("latest") => parts.next().is_none(),
        Some("tag") => {
            parts.next().is_some_and(|tag| {
                // Public versioned tags, not user profiles, issues, comments, or downloads.
                let number = tag.strip_prefix('v').unwrap_or(tag);
                number.starts_with(|c: char| c.is_ascii_digit()) && number.contains('.')
            }) && parts.next().is_none()
        }
        _ => false,
    }
}

/// Optional, exact public release index for an already-catalogued official topic.
pub(crate) fn official_release_index(query: &str) -> Option<&'static str> {
    const PYTHON_INDEX: &str = "https://www.python.org/downloads/";
    (query == PYTHON.questions[0].1 && primary(query, PYTHON_INDEX)).then_some(PYTHON_INDEX)
}

/// A specific publisher's written design guide, not a live example or a verified UI.
pub(crate) fn design_reference(first_query: &str) -> Option<&'static str> {
    (first_query == DASHBOARD.questions[0].1).then_some(
        "https://grafana.com/docs/learning-hub/build-a-dashboard/03-how-a-dashboard-is-built-and-shared/06-dashboard-reference/",
    )
}

/// Identifies exact first-party release/publication URLs for the first static
/// query of a timely plan. This is source provenance, not a claim of recency:
/// the caller still verifies the published version/date from opened content.
pub(crate) fn primary(query: &str, url: &str) -> bool {
    let Some((host, path)) = clean_source_url(url) else {
        return false;
    };
    let q = |brief: Brief| query == brief.questions[0].1;
    let official_docs = (q(RUST_DOC)
        && host == "doc.rust-lang.org"
        && ["std", "reference", "edition-guide", "stable", "book"]
            .iter()
            .any(|p| path_prefix(path, p)))
        || (q(PYTHON_DOC)
            && host == "docs.python.org"
            && ["3/library", "3/reference", "3/howto", "3/whatsnew"]
                .iter()
                .any(|p| path_prefix(path, p)))
        || (q(NODE_DOC)
            && host == "nodejs.org"
            && ["api", "docs", "en/learn"]
                .iter()
                .any(|p| path_prefix(path, p)))
        || (q(REACT_DOC)
            && host == "react.dev"
            && ["reference", "learn", "blog"]
                .iter()
                .any(|p| path_prefix(path, p)))
        || (q(NEXT_DOC)
            && matches!(host, "nextjs.org" | "www.nextjs.org")
            && path_prefix(path, "docs"))
        || (q(SLINT_DOC)
            && host == "docs.slint.dev"
            && ["latest", "releases"].iter().any(|p| path_prefix(path, p)))
        || (q(WCAG_DOC)
            && matches!(host, "w3.org" | "www.w3.org")
            && ["WAI/WCAG21", "WAI/WCAG22"]
                .iter()
                .any(|p| path_prefix(path, p)))
        || (q(VUE_DOC)
            && host == "vuejs.org"
            && ["guide", "api", "about"]
                .iter()
                .any(|p| path_prefix(path, p)))
        || (q(VITE_DOC)
            && host == "vite.dev"
            && ["guide", "config"].iter().any(|p| path_prefix(path, p)))
        || (q(OLLAMA_DOC)
            && host == "docs.ollama.com"
            && ["api", "integration", "capabilities"]
                .iter()
                .any(|p| path_prefix(path, p)));
    if official_docs {
        return true;
    }
    if q(RUST) || q(RUST_DOC) {
        (matches!(host, "rust-lang.org" | "www.rust-lang.org") && path.is_empty())
            || (host == "blog.rust-lang.org"
                && path
                    .split('/')
                    .next_back()
                    .is_some_and(|p| p.starts_with("Rust-1.")))
            || github_release(host, path, "rust-lang", "rust")
    } else if q(PYTHON) || q(PYTHON_DOC) {
        (matches!(host, "python.org" | "www.python.org") && path_prefix(path, "downloads"))
            || (host == "docs.python.org" && path_prefix(path, "3/whatsnew"))
            || github_release(host, path, "python", "cpython")
    } else if q(NODE) || q(NODE_DOC) {
        (host == "nodejs.org"
            && [
                "en/download",
                "en/about/previous-releases",
                "en/blog/release",
                "dist",
                "download/release",
            ]
            .iter()
            .any(|p| path_prefix(path, p)))
            || github_release(host, path, "nodejs", "node")
    } else if q(REACT) || q(REACT_DOC) {
        (host == "react.dev" && ["versions", "blog"].iter().any(|p| path_prefix(path, p)))
            || github_release(host, path, "facebook", "react")
    } else if q(NEXT) || q(NEXT_DOC) {
        (matches!(host, "nextjs.org" | "www.nextjs.org") && path_prefix(path, "blog"))
            || github_release(host, path, "vercel", "next.js")
    } else if q(SLINT) || q(SLINT_DOC) {
        (matches!(host, "slint.dev" | "www.slint.dev") && path_prefix(path, "blog"))
            || github_release(host, path, "slint-ui", "slint")
    } else if q(WCAG) || q(WCAG_DOC) {
        matches!(host, "w3.org" | "www.w3.org")
            && ["TR/WCAG20", "TR/WCAG21", "TR/WCAG22", "TR/WCAG2"]
                .iter()
                .any(|p| path_prefix(path, p))
    } else if q(VUE) || q(VUE_DOC) {
        (host == "blog.vuejs.org" && path_prefix(path, "posts"))
            || (host == "vuejs.org" && path_prefix(path, "about/releases"))
            || github_release(host, path, "vuejs", "core")
    } else if q(VITE) || q(VITE_DOC) {
        (host == "vite.dev" && ["releases", "blog"].iter().any(|p| path_prefix(path, p)))
            || github_release(host, path, "vitejs", "vite")
    } else if q(OLLAMA) || q(OLLAMA_DOC) {
        (host == "ollama.com" && path_prefix(path, "blog"))
            || github_release(host, path, "ollama", "ollama")
    } else {
        false
    }
}

/// Whether an already-normalized, opened page has visible signals of the
/// genre in the first approved visual-reference query. This is a relevance
/// filter, not a source claim, trust verdict, or authorization to use text.
pub(crate) fn relevant_design(first_query: &str, page: &str) -> bool {
    // The extractor reports HTML tag counts, not words in the page or signals
    // that a dashboard itself has a menu, a table or a working interaction.
    let page = if page.starts_with("Estrutura observada no HTML (não é captura visual):") {
        page.split_once('\n').map_or("", |(_, content)| content)
    } else {
        page
    };
    let mut stop = page.len().min(12_288);
    while !page.is_char_boundary(stop) {
        stop -= 1;
    }
    static URLS: std::sync::LazyLock<regex::Regex> =
        std::sync::LazyLock::new(|| regex::Regex::new(r#"(?i)https?://[^\s<>\]]+"#).unwrap());
    let visible = URLS.replace_all(&page[..stop], " ");
    let body = fold(&visible);
    let words: Vec<_> = body
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(1800)
        .collect();
    if words.len() < 5 {
        return false;
    }
    let any = |markers: &[&str]| markers.iter().any(|w| words.contains(w));
    let phrase = |term: &[&str]| words.windows(term.len()).any(|w| w == term);
    let groups = |sets: &[&[&str]]| sets.iter().filter(|set| any(set)).count();
    let q = |kind: Brief| first_query == kind.questions[0].1;
    let store_signals = || {
        any(&[
            "catalog",
            "catalogue",
            "catalogo",
            "product",
            "products",
            "produto",
            "produtos",
            "colecao",
            "collections",
            "storefront",
            "ecommerce",
        ]) && any(&[
            "price", "prices", "preco", "precos", "cart", "carrinho", "checkout", "sku", "vitrine",
            "estoque", "shipping", "frete", "tamanhos", "sizes",
        ])
    };
    if q(DASHBOARD) {
        // The English word "live" is a fashion brand in Brazil. Neither a
        // brand name nor an incidental "dashboard" link makes a data panel.
        any(&[
            "dashboard",
            "dashboards",
            "painel",
            "paineis",
            "observatorio",
        ]) && (any(&[
            "indicador",
            "indicadores",
            "indicator",
            "indicators",
            "metrica",
            "metricas",
            "metric",
            "metrics",
            "kpi",
            "kpis",
            "dataset",
            "datasets",
        ]) || phrase(&["data", "source"])
            || phrase(&["fonte", "de", "dados"]))
            && groups(&[
                &[
                    "grafico",
                    "graficos",
                    "chart",
                    "charts",
                    "graph",
                    "graphs",
                    "visualizacao",
                    "visualization",
                ],
                &[
                    "tabela", "tabelas", "table", "tables", "dataset", "datasets", "serie",
                    "series",
                ],
                &[
                    "filtro", "filtros", "filter", "filters", "mapa", "mapas", "map", "maps",
                ],
            ]) >= 1
            && !((any(&[
                "moda",
                "fashion",
                "leggings",
                "roupa",
                "roupas",
                "vestuario",
                "activewear",
            ]) && store_signals())
                && !any(&[
                    "dataset",
                    "datasets",
                    "metrica",
                    "metricas",
                    "metrics",
                    "indicadores",
                    "indicators",
                    "kpi",
                    "kpis",
                ]))
    } else if q(STORE) || q(CLOTHING) || q(BOOKSHOP) || q(STATIONERY) {
        store_signals()
            && (!q(CLOTHING)
                || any(&[
                    "moda",
                    "fashion",
                    "roupas",
                    "clothing",
                    "vestuario",
                    "leggings",
                    "camiseta",
                    "camisas",
                    "shirts",
                    "dress",
                ]))
            && (!q(STATIONERY) || any(&["stationery","notebooks","papelaria","cadernos","pencils","pens"]))
            && (!q(BOOKSHOP)
                || any(&[
                    "livro",
                    "livros",
                    "books",
                    "livraria",
                    "bookshop",
                    "bookstore",
                    "isbn",
                    "authors",
                ]))
    } else if q(CAFE) {
        any(&["cafe", "cafeteria", "coffee", "espresso"])
            && groups(&[
                &["cardapio", "menu", "pedido", "order", "cafes", "drinks"],
                &[
                    "horario",
                    "horarios",
                    "hours",
                    "visit",
                    "visite",
                    "endereco",
                    "address",
                    "localizacao",
                    "location",
                ],
                &[
                    "espresso", "coado", "pastry", "pastries", "bebidas", "latte", "graos", "beans",
                ],
            ]) >= 2
    } else if q(SLIDES) {
        any(&[
            "slide",
            "slides",
            "deck",
            "apresentacao",
            "presentation",
            "keynote",
            "powerpoint",
        ]) && (groups(&[
            &[
                "speaker",
                "apresentador",
                "narrative",
                "narrativa",
                "roteiro",
                "notes",
            ],
            &[
                "visual",
                "layout",
                "storytelling",
                "typography",
                "tipografia",
                "hierarchy",
                "hierarquia",
            ],
            &["slide", "slides", "deck", "diapositivo", "keynote"],
        ]) >= 2
            || words.windows(2).any(|w| {
                matches!(w[0], "slide" | "diapositivo") && w[1].bytes().all(|b| b.is_ascii_digit())
            }))
    } else if q(PORTFOLIO) {
        (any(&["portfolio", "portfolios", "projetos", "projects"]) || phrase(&["case", "study"]))
            && groups(&[
                &[
                    "projeto", "projetos", "project", "projects", "works", "cases", "estudo",
                ],
                &[
                    "contato",
                    "contact",
                    "sobre",
                    "about",
                    "perfil",
                    "profile",
                    "testimonials",
                ],
                &[
                    "processo",
                    "process",
                    "resultado",
                    "resultados",
                    "outcome",
                    "impacto",
                    "impact",
                ],
            ]) >= 2
    } else if q(INTERFACE) {
        (any(&["interface", "ui", "aplicativo", "app", "application"])
            || phrase(&["design", "system"]))
            && groups(&[
                &[
                    "component",
                    "components",
                    "componente",
                    "componentes",
                    "botao",
                    "button",
                    "buttons",
                    "dialog",
                ],
                &[
                    "navegacao",
                    "navigation",
                    "menu",
                    "menus",
                    "tab",
                    "tabs",
                    "abas",
                    "shortcut",
                ],
                &[
                    "interacao",
                    "interaction",
                    "keyboard",
                    "teclado",
                    "accessibility",
                    "acessibilidade",
                ],
            ]) >= 2
    } else if q(EDITORIAL) {
        any(&[
            "editorial",
            "revista",
            "magazine",
            "publication",
            "publicacao",
            "artigo",
            "article",
            "edition",
            "edicao",
        ]) && groups(&[
            &[
                "capitulo",
                "capitulos",
                "chapter",
                "chapters",
                "paginas",
                "pages",
                "sumario",
                "index",
            ],
            &[
                "tipografia",
                "typography",
                "colunas",
                "columns",
                "layout",
                "grid",
                "diagramacao",
            ],
            &[
                "autor", "autores", "author", "authors", "redacao", "editor", "download",
            ],
        ]) >= 2
    } else if q(BRAND) {
        any(&[
            "marca",
            "brand",
            "branding",
            "identidade",
            "identity",
            "logotipo",
            "logo",
            "wordmark",
        ]) && groups(&[
            &[
                "logo",
                "logotipo",
                "wordmark",
                "marks",
                "simbolo",
                "symbol",
                "guide",
                "guidelines",
            ],
            &["palette", "paleta", "cores", "colors", "colour", "color"],
            &[
                "typography",
                "tipografia",
                "fonte",
                "fonts",
                "font",
                "legibility",
                "legibilidade",
            ],
        ]) >= 2
    } else if q(GRAPHIC) {
        any(&[
            "cartaz",
            "poster",
            "flyer",
            "folheto",
            "brochure",
            "sinalizacao",
            "signage",
            "infografico",
            "infographic",
            "banner",
        ]) && groups(&[
            &[
                "tipografia",
                "typography",
                "fonte",
                "font",
                "legibilidade",
                "readability",
            ],
            &[
                "composicao",
                "hierarquia",
                "hierarchy",
                "composition",
                "layout",
                "grid",
            ],
            &[
                "ilustracao",
                "illustration",
                "print",
                "impressao",
                "graphic",
                "grafico",
            ],
        ]) >= 2
    } else if q(CREATIVE_VISUAL) {
        any(&["design", "visual", "ilustracao", "illustration", "artwork"])
            && groups(&[
                &[
                    "typography",
                    "tipografia",
                    "contraste",
                    "contrast",
                    "cores",
                    "colors",
                ],
                &[
                    "composicao",
                    "composition",
                    "hierarchy",
                    "hierarquia",
                    "layout",
                    "grid",
                ],
                &[
                    "identidade",
                    "identity",
                    "mockup",
                    "wireframe",
                    "illustration",
                    "ilustracao",
                ],
            ]) >= 2
    } else if q(SITE) {
        groups(&[
            &[
                "projetos", "projects", "services", "servicos", "products", "produtos", "articles",
                "artigos",
            ],
            &[
                "contact",
                "contato",
                "localizacao",
                "location",
                "hours",
                "horarios",
                "direcoes",
            ],
            &[
                "sobre",
                "about",
                "navigation",
                "navegacao",
                "categories",
                "categorias",
                "menu",
            ],
        ]) >= 2
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recommends_curated_version_research_and_never_inserts_custom_words() {
        let rust =
            choose("Qual é a versão estável mais recente do Rust para ProjetoZINCO42?").unwrap();
        assert!(!rust.creative && rust.timely);
        assert!(rust.objective.contains("Rust"));
        assert!(
            rust.questions
                .iter()
                .all(|(q, t)| !q.contains("ZINCO") && !t.contains("ZINCO"))
        );
        assert!(suggest("Qual é a última versão do Node.js?").is_some());
        assert!(choose("Qual é a versão atual do Rust e Python?").is_none());
        assert!(choose("Qual é a versão atual do ProdutoSecreto?").is_none());
    }

    #[test]
    fn recommends_original_site_and_store_references_without_customer_details() {
        for (prompt, expected) in [
            ("Crie um site para a Cafeteria Zinco42", CAFE.objective),
            ("Monte uma loja virtual com um catálogo", STORE.objective),
            ("Crie uma loja local de papelaria ZINCO42 com carrinho", STATIONERY.objective),
            (
                "Faça uma landing page original para ZINCO42",
                PORTFOLIO.objective,
            ),
        ] {
            let picked = choose(prompt).expect(prompt);
            assert_eq!(picked.objective, expected);
            assert!(picked.creative && !picked.timely);
            assert!(!picked.objective.contains("42"));
            assert!(picked.questions.iter().all(|(_, q)| !q.contains("42")));
        }
    }

    #[test]
    fn explicit_off_local_questions_and_unsafe_scope_do_not_start_auto() {
        for prompt in [
            "Crie um website, mas sem pesquisar agora.",
            "Crie um site e não quero que você faça pesquisa.",
            "Crie uma loja com Web Desligada.",
            "Faça um site para usar offline.",
            "Não pesquise: qual a versão atual do Rust?",
            "Não crie um site.",
            "Qual a versão atual do Rust no meu computador?",
            "Explique o que é um site",
            "Crie uma planilha em Python",
            "Faça um relatório narrativo do meu projeto",
            "Crie um site e publique-o",
            "Crie site igual e copie o conteúdo",
            "Crie loja e compre os produtos",
            "Crie uma loja e envie e-mail a fulano",
            "Crie site e invada o servidor",
            "Pesquise a versão atual do Rust nesta intranet",
            "Crie site com senha: agora42",
            "Crie site para pessoa@example.test",
            "Crie site conforme https://example.test",
            r"Crie site usando D:\Dados\Empresa",
            "Qual a versão atual instalada de React?",
        ] {
            assert!(
                suggest(prompt).is_none(),
                "unexpected Auto research: {prompt}"
            );
        }
    }
    #[test]
    fn creative_references_cover_non_website_formats_without_triggering_on_design_mentions() {
        for (prompt, expected) in [
            ("Crie um painel de dados para ZINCO42", DASHBOARD.objective),
            (
                "Redesenhe a interface do aplicativo ZINCO42",
                INTERFACE.objective,
            ),
            ("Faça slides de apresentação para ZINCO42", SLIDES.objective),
            ("Produza um projeto editorial ZINCO42", EDITORIAL.objective),
            ("Crie uma identidade visual ZINCO42", BRAND.objective),
            (
                "Crie uma peça gráfica original para ZINCO42",
                GRAPHIC.objective,
            ),
            (
                "Proponha uma composição visual ZINCO42",
                CREATIVE_VISUAL.objective,
            ),
            (
                "Crie uma loja virtual de roupas ZINCO42",
                CLOTHING.objective,
            ),
            ("Crie um site de loja de livros ZINCO42", BOOKSHOP.objective),
        ] {
            let brief = choose(prompt).unwrap_or_else(|| panic!("missing visual brief: {prompt}"));
            assert_eq!(brief.objective, expected);
            assert!(
                brief.creative
                    && brief
                        .questions
                        .iter()
                        .all(|(_, query)| !query.contains("ZINCO42"))
            );
        }
        for prompt in [
            "Explique padrões de design de software",
            "O que é design editorial?",
            "Crie um design de algoritmo",
            "Faça design",
            "Proponha a arquitetura de um banco de dados",
            "Como criar um dashboard?",
            "Crie um app de linha de comando",
            "Crie uma apresentação visual, sem consultar a internet",
        ] {
            assert!(
                suggest(prompt).is_none(),
                "unexpected design research: {prompt}"
            );
        }
    }

    #[test]
    fn primary_sources_require_exact_first_query_domain_and_release_path() {
        for (brief, url) in [
            (RUST, "https://blog.rust-lang.org/2025/01/01/Rust-1.84.0/"),
            (
                PYTHON,
                "https://www.python.org/downloads/release/python-3140/",
            ),
            (NODE, "https://nodejs.org/en/blog/release/v22.16.0"),
            (REACT, "https://react.dev/versions"),
            (
                NEXT,
                "https://github.com/vercel/next.js/releases/tag/v16.0.0",
            ),
            (SLINT, "https://github.com/slint-ui/slint/releases/latest"),
            (WCAG, "https://www.w3.org/TR/WCAG22/"),
            (VUE, "https://github.com/vuejs/core/releases"),
            (VITE, "https://vite.dev/blog/announcing-vite7"),
            (
                OLLAMA,
                "https://github.com/ollama/ollama/releases/tag/v0.1.0",
            ),
        ] {
            assert!(primary(brief.questions[0].1, url), "{url}");
            assert!(!primary(brief.questions[1].1, url), "{url}");
        }
        for url in [
            "http://github.com/rust-lang/rust/releases/latest",
            "https://github.com:443/rust-lang/rust/releases/latest",
            "https://github.com/rust-lang/rust/releases/latest?token=TEST",
            "https://github.com/rust-lang/rust/releases/latest#discussion",
            "https://rust-lang.org@example.invalid/",
            "https://github.com.example.invalid/rust-lang/rust/releases/latest",
            "https://github.com/rust-lang/rust-not-official/releases",
            "https://github.com/other/rust/releases/latest",
            "https://github.com/rust-lang/rust/issues/123",
            "https://github.com/rust-lang/rust/releases/tag/v1.0.0/extra",
            "https://github.com/rust-lang/rust/releases/%74ag/v1.0.0",
            "https://github.com/rust-lang/rust/releases/../issues",
            "https://users.rust-lang.org/t/version",
            "https://www.rust-lang.org//",
            "https://example.invalid/rust-version",
        ] {
            assert!(!primary(RUST.questions[0].1, url), "{url}");
        }
        assert!(!primary(CAFE.questions[0].1, "https://www.rust-lang.org/"));
        assert!(!primary(RUST.questions[0].1, "https://react.dev/versions"));
    }

    #[test]
    fn current_documentation_migrations_and_explicit_uncertainty_are_local_classification() {
        for (prompt, wanted) in [
            (
                "A API de componentes do Slint mudou? Como uso com a versão instalada?",
                SLINT_DOC,
            ),
            (
                "Preciso conferir a documentação atual do React para migrar o ProjetoZINCO42",
                REACT_DOC,
            ),
            (
                "A API do Python é compatível com a versão instalada?",
                PYTHON_DOC,
            ),
        ] {
            let plan = choose(prompt).expect(prompt);
            assert_eq!(plan.objective, wanted.objective);
            assert!(
                plan.questions
                    .iter()
                    .all(|(_, query)| !query.contains("ZINCO42"))
            );
        }
        for local_or_stable in [
            "O que é Python?",
            "O que é a API do React?",
            "Qual é a versão instalada do Slint?",
            "Esta API do React aceita componentes?",
        ] {
            assert!(suggest(local_or_stable).is_none(), "{local_or_stable}");
        }
        let uncertain = "Não tenho certeza se a API aceita componentes. ProjetoZINCO42.";
        assert!(after_uncertain("Esta API do React aceita componentes?", uncertain).is_some());
        assert!(after_uncertain("Qual é a versão do Rust?", "I cannot verify that.").is_some());
        for prompt in [
            "O que é a API do React?",
            "Qual é a versão instalada do Slint?",
            "Esta API desconhecida aceita componentes?",
            "Sem internet: esta API do React aceita componentes?",
            "Crie um dashboard",
        ] {
            assert!(after_uncertain(prompt, uncertain).is_none(), "{prompt}");
        }
        for confident_or_quoted in [
            "A API aceita componentes.",
            "> Não tenho certeza.\nA resposta acima era uma citação.",
            "```\nNão tenho certeza\n```",
        ] {
            assert!(
                after_uncertain("Esta API do React aceita componentes?", confident_or_quoted)
                    .is_none()
            );
        }
        let react = REACT_DOC.questions[0].1;
        assert!(primary(react, "https://react.dev/reference/react"));
        assert!(primary(
            react,
            "https://github.com/facebook/react/releases/tag/v19.0.0"
        ));
        assert!(!primary(
            react,
            "https://github.com/facebook/react/issues/1"
        ));
        assert!(!primary(
            react,
            "https://react.dev.example.invalid/reference/react"
        ));
        assert!(primary(
            SLINT_DOC.questions[0].1,
            "https://docs.slint.dev/latest/docs/slint/"
        ));
        assert!(primary(
            NEXT_DOC.questions[0].1,
            "https://nextjs.org/docs/app/guides/upgrading"
        ));
    }

    #[test]
    fn visual_reference_must_show_the_requested_genre() {
        let q = DASHBOARD.questions[0].1;
        let fashion = "LIVE! Roupas e leggings. Coleção nova. Produtos à venda, preços e carrinho.";
        assert!(!relevant_design(
            q,
            "Estrutura observada no HTML (não é captura visual): nav: 3, table: 1.\nDownload the dashboard and monitor performance metrics from a convenient interface."
        ));
        assert!(!relevant_design(
            q,
            "Dashboard app landing page: chart previews and table images direct visitors to download the application."
        ));
        assert!(relevant_design(
            q,
            "Estrutura observada no HTML (não é captura visual): nav: 3, table: 1.\nDashboard with project metrics, charts and an accessible summary of regional data."
        ));
        assert!(!relevant_design(q, fashion));
        assert!(!relevant_design(
            q,
            "Dashboard da conta. LIVE roupas leggings e moda. Produtos, catálogo e carrinho. Filtros no catálogo."
        ));
        assert!(relevant_design(
            q,
            "Painel de indicadores de mobilidade. Gráficos por cidade, tabela anual e filtros de período."
        ));
        assert!(relevant_design(
            q,
            "Public health dashboard: interactive metrics, charts, datasets, trends and regional filters."
        ));
        assert!(!relevant_design(
            q,
            "Painel: uma página sobre páginas em geral sem dados visíveis."
        ));
        assert!(relevant_design(CLOTHING.questions[0].1, fashion));
        assert!(!relevant_design(BOOKSHOP.questions[0].1, fashion));
        assert!(relevant_design(
            SLIDES.questions[0].1,
            "Public presentation deck: slide 1, visual hierarchy, speaker notes and a title."
        ));
        assert!(!relevant_design(SLIDES.questions[0].1, fashion));
        assert!(!relevant_design(
            "unapproved query",
            "Public health dashboard metrics charts data and tables."
        ));
        assert!(!relevant_design(
            q,
            &format!(
                "{} Painel completo com métricas, gráficos e tabelas.",
                "x".repeat(12500)
            )
        ));
    }
}
