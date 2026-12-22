//! A bounded, static hint at generation time, not a scorer, permission or user requirement.
//! Select by the deliverable named first, not by the industry it will serve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Kind { Shop, CompleteShop, Interface, Service, Program, Data, Document }

fn kind(word: &str) -> Option<Kind> {
    Some(match word {
        "loja" | "ecommerce" | "boutique" | "vitrine" | "store" | "shop" => Kind::Shop,
        "site" | "website" | "html" | "dashboard" | "painel" | "interface" | "tela"
        | "landing" | "página" | "pagina" | "aplicativo" | "app" => Kind::Interface,
        "api" | "endpoint" | "serviço" | "servico" | "backend" | "service" => Kind::Service,
        "cli" | "script" | "biblioteca" | "library" | "programa" | "sistema" | "ferramenta"
        | "utilitário" | "utilitario" | "automação" | "automacao" => Kind::Program,
        "relatório" | "relatorio" | "planilha" | "análise" | "analise" | "dataset"
        | "report" | "spreadsheet" => Kind::Data,
        "guia" | "manual" | "tutorial" | "documentação" | "documentacao" | "readme" | "guide" => Kind::Document,
        _ => return None,
    })
}

fn creation_verb(w: &str) -> bool {
    matches!(w, "crie" | "cria" | "criar" | "faça" | "faca" | "faz" | "fazer"
        | "programe" | "programa" | "programar" | "construa" | "construir" | "desenvolva"
        | "desenvolver" | "implemente" | "implementar" | "monte" | "monta" | "montar"
        | "escreva" | "escrever" | "gere" | "gerar" | "create" | "build" | "write")
}

pub(super) fn select(objective: &str) -> Option<Kind> {
    // Never echo free-form text into the system message. Bound both search and allocation.
    let prefix = &objective[..objective.floor_char_boundary(objective.len().min(512))];
    let lower = prefix.trim_start().to_lowercase();
    let clause = lower.split(['\n', ';', '!', '?', '.', ':', '"', '`', '“']).next()?;
    let words: Vec<_> = clause.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(32).collect();
    let verb = words.iter().take(10).position(|w| creation_verb(w))?;
    // A reference to creation in a question, explanation or quotation is not a request to create.
    if !words[..verb].iter().all(|w| matches!(*w,
        "por"|"favor"|"please"|"quero"|"que"|"você"|"voce"|"me"|"pode"|"poderia"
        |"preciso"|"de"|"para"|"mim"|"ajude"|"a"|"gostaria"|"you"|"can"|"could"|"to")) {
        return None;
    }
    let object = &words[verb+1..];
    // Match the primary artifact, not nested topics ("resumo sobre lojas", "logo para um site").
    let idx = object.iter().position(|w| !matches!(*w,
        "um"|"uma"|"o"|"a"|"os"|"as"|"me"|"para"|"pra"|"mim"|"the"|"an"|"new"|"novo"|"nova"
        |"pequeno"|"pequena"|"simples"|"completo"|"completa"|"complete"|"full"|"profissional"))?;
    let primary = match &object[idx..] {
        ["e", "commerce", ..] => Kind::Shop,
        ["back", "end", ..] => Kind::Service,
        _ => kind(object[idx])?,
    };
    // Only specialize a web surface as commerce, not an API in a retail project.
    let shop_idx = if primary == Kind::Shop {
        Some(idx + usize::from(object[idx] == "e"))
    } else if primary == Kind::Interface && matches!(object[idx], "site"|"website"|"html"|"página"|"pagina"|"landing"|"interface") {
        object[idx+1..].iter().take(8).position(|w| matches!(*w,
            "loja"|"ecommerce"|"vendas"|"catálogo"|"catalogo"|"shop"|"store"))
            .map(|relative| idx + 1 + relative)
    } else {
        None
    };
    let Some(shop_idx) = shop_idx else { return Some(primary); };
    if object[shop_idx] != "vitrine" && full_shop(object, idx, shop_idx) {
        return Some(Kind::CompleteShop);
    }
    Some(Kind::Shop)
}

fn full_shop(words: &[&str], primary: usize, shop: usize) -> bool {
    let complete = |w| matches!(w, "completo"|"completa"|"complete"|"full");
    if words.get(shop + 1).is_some_and(|w| complete(*w))
        || words[..primary].iter().any(|w| complete(*w))
        || (primary != shop && words.get(primary + 1).is_some_and(|w| complete(*w)))
    {
        return true;
    }
    // Look for features being requested, not "sem login ou checkout" or a niche/product name.
    let mut requested = false;
    for word in &words[shop + 1..] {
        match *word {
            "com"|"inclua"|"incluindo"|"tenha"|"deve"|"with"|"including" => requested = true,
            "sem"|"não"|"nao"|"exceto"|"without"|"except"|"no" => requested = false,
            "login"|"autenticação"|"autenticacao"|"checkout"|"pagamento"|"payment" if requested => return true,
            _ => {}
        }
    }
    false
}

impl Kind {
    pub(super) fn is_surface(self) -> bool { matches!(self, Self::Shop | Self::CompleteShop | Self::Interface) }

    fn guide(self) -> &'static str {
        match self {
            Self::Shop => "Loja: faça a pessoa escolher entre itens distintos usando atributos que importam nesse nicho e concluir a ação principal. Mostre o efeito e como corrigir uma escolha. Use preço e estoque fictícios coerentes apenas se couberem; sem compra real. Se houver carrinho, alterar quantidade deve recalcular o total. Dê destaque ao produto; mantenha o fluxo usável por teclado e em tela estreita.",
            Self::CompleteShop => "Loja completa: catálogo e detalhe de produto com identidade do nicho. Entregue login e saída de conta de demonstração, carrinho persistente ao recarregar (adicionar, alterar, remover e recalcular total), checkout com pagamento simulado, erro recuperável e confirmação do pedido. Identifique o modo demo, sem credenciais reais nem dados de cartão. Confira total e percurso em tela estreita e por teclado. Respeite exclusões do pedido. Se produção for explícita, use integração segura com sessão no servidor e provedor oficial em sandbox; não apresente simulação como operação real.",
            Self::Interface => "Interface: organize a hierarquia visual em torno da decisão principal, com informação específica e controles rotulados. Faça o percurso mudar um estado observável e continuar utilizável em tela estreita e por teclado. Evite links sem destino ou ações de enfeite.",
            Self::Service => "Serviço: defina o contrato que um consumidor realmente usaria. Mostre entrada e saída representativas; trate uma entrada inválida sem efeito parcial. Verifique o resultado pelo ponto de entrada, não por nomes de funções.",
            Self::Program => "Programa: comece pelo comando ou chamada real de quem vai usar. Entregue um percurso completo com entrada representativa, saída útil e erro recuperável. Verifique o resultado com uma expectativa independente da implementação.",
            Self::Data => "Dados: parta da decisão a tomar; nomeie unidade, período e origem. Distinga amostra de medição. Confira um resultado por cálculo independente e trate a ausência de dados. Não invente números só para preencher espaço.",
            Self::Document => "Documento: comece pela decisão ou tarefa do leitor. Dê um exemplo contextual que possa seguir, o sinal de êxito e o que fazer se der errado. Diferencie fatos, hipóteses e lacunas; não invente referências.",
        }
    }

    pub(super) fn append(self, system: &mut String) {
        system.push_str("\nQualidade da entrega: use o público, o contexto e as restrições do pedido. Se a escolha ficou aberta, assuma um recorte coerente, sem inventar requisitos; prefira um fluxo completo a volume decorativo. ");
        system.push_str(self.guide());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn complete_shop_is_opt_in_and_keeps_the_demo_honest() {
        for input in [
            "Crie uma loja completa de café",
            "Crie uma completa loja de café",
            "Faça um site completo para uma loja",
            "Monte um e-commerce completo para canecas",
            "Crie uma loja local com catálogo, carrinho, login e pagamento simulado",
            "Faça uma loja de plantas com checkout",
            "Build a full store with login",
            "Crie uma loja completa para produção",
        ] {
            let kind = select(input).unwrap();
            assert_eq!(kind, Kind::CompleteShop, "{input}");
            assert!(kind.is_surface(), "{input}");
            let mut prompt = String::new();
            kind.append(&mut prompt);
            for expected in ["login e saída", "detalhe de produto", "persistente ao recarregar",
                "recalcular total", "pagamento simulado", "erro recuperável", "confirmação",
                "sem credenciais reais", "provedor oficial em sandbox", "não apresente simulação"] {
                assert!(prompt.contains(expected), "{expected}");
            }
            assert!(prompt.len() <= 825, "{} bytes", prompt.len());
        }
        for (input, expected) in [
            ("Crie uma loja de qualquer coisa", Kind::Shop),
            ("Crie uma vitrine completa de plantas", Kind::Shop),
            ("Crie uma loja de artigos sobre pagamento", Kind::Shop),
            ("Crie uma loja simples sem login nem checkout", Kind::Shop),
            ("Crie uma loja de catálogo completo", Kind::Shop),
            ("Crie uma API para uma loja completa com login", Kind::Service),
            ("Crie um dashboard completo com login", Kind::Interface),
        ] {
            let kind = select(input).unwrap();
            assert_eq!(kind, expected, "{input}");
            let mut prompt = String::new();
            kind.append(&mut prompt);
            assert!(!prompt.contains("pagamento simulado"), "{input}");
        }
    }
    #[test]
    fn routes_by_deliverable_not_by_industry_and_stays_bounded() {
        for (input, want) in [
            ("Crie uma loja de qualquer coisa", Kind::Shop),
            ("Pode programar uma loja?", Kind::Shop),
            ("Faça um site de vendas em html", Kind::Shop),
            ("Crie uma API para uma loja", Kind::Service),
            ("Faça pra mim um e-commerce de café", Kind::Shop),
            ("Crie um back-end para a loja", Kind::Service),
            ("Crie um CLI para uma loja", Kind::Program),
            ("Crie uma planilha de vendas da loja", Kind::Data),
            ("Escreva um guia para o painel de uma loja", Kind::Document),
            ("Construa um dashboard de pressão das bombas", Kind::Interface),
        ] {
            let k = select(input).unwrap(); assert_eq!(k, want, "{input}");
            let mut prompt = String::new(); k.append(&mut prompt);
            assert!(prompt.len() <= 670, "{} bytes", prompt.len());
        }
        for input in ["Como criar uma loja?", "Explique uma API", "Pesquise site de loja",
            "Não crie um site", "Crie um logo para um site", "Crie um resumo sobre uma loja",
            "Corrija o botão de uma loja", "O que é uma página?", "Analise: crie uma loja",
            "Revise o rascunho\nCrie um site", "O arquivo diz “crie uma loja”", "Oi"] {
            assert_eq!(select(input), None, "{input}");
        }
    }
}
