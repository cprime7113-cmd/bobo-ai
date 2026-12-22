use crate::{App, ArticleCard, Event, InternetLevel, ResearchChoice, Result, Review, State};
use crate::{
    article_cards::{ArticleEvidence, PageKind, SourceLink, SupportedSummary},
    auto_policy, engine,
    history::WebSource,
    snapshot_size, web,
};
use serde_json::{Value, json};
use slint::{
    ComponentHandle, Image, LogicalPosition, LogicalSize, Model, ModelRc, PlatformError,
    SharedString, VecModel,
    platform::{
        Key, Platform, PointerEventButton, WindowAdapter, WindowEvent, set_platform,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    net::{Ipv4Addr, TcpListener},
    path::{Path, PathBuf},
    rc::Rc,
    sync::mpsc::{self, Receiver, TryRecvError},
};

const FIXTURE: &str = "GUME_QA_PREVIEW_DIR";
const LABEL: &str = "Imagens ilustrativas · Prévia";
const TITLE: &str = "Conversa de demonstração";
const PROMPT: &str = "Você tem sugestões de leituras sobre cultura, natureza e turismo no Brasil?";
const QUERY: &str = "Qual a versão estável atual do Python?";
const DRAFT: &str = "Rascunho de teste, que deve voltar ao parar.";
const ANSWER: &str = "Demonstração visual: exemplos ilustrativos. Estes cartões mostram como o Gume organiza fontes; não são notícias verificadas.";
const PUBLIC: &str = "https://www.gov.br/cultura/pt-br";

struct HiddenSoftware;
impl Platform for HiddenSoftware {
    fn create_window_adapter(&self) -> std::result::Result<Rc<dyn WindowAdapter>, PlatformError> {
        Ok(MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer))
    }
}

pub(crate) fn install_platform() -> Result<()> {
    set_platform(Box::new(HiddenSoftware))?;
    Ok(())
}

fn ensure(ok: bool, note: &str) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(note.to_owned().into())
    }
}

fn path_in(root: &Path, name: &str) -> Result<PathBuf> {
    let candidate = root.join(name);
    let real = candidate.canonicalize()?;
    ensure(
        real.parent() == Some(root) && crate::windows::regular(&candidate).is_ok(),
        "O recurso não é um arquivo regular no diretório da fixture.",
    )?;
    Ok(real)
}

fn asset(root: &Path, name: &str) -> Result<Option<Image>> {
    let candidate = root.join(name);
    if !candidate.exists() {
        return Ok(None);
    }
    let real = path_in(root, name)?;
    ensure(
        fs::metadata(&real)?.len() <= 4_000_000,
        "Ilustração acima de 4 MB.",
    )?;
    let img = Image::load_from_path(&real)?;
    let size = img.size();
    ensure(
        size.width > 0 && size.height > 0 && size.width <= 2048 && size.height <= 2048,
        "Dimensões inválidas para ilustração local.",
    )?;
    Ok(Some(img))
}

fn key(a: &App, k: Key) {
    let text: SharedString = char::from(k).to_string().into();
    a.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    a.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn moved(a: &App, point: (f32, f32)) {
    a.window().dispatch_event(WindowEvent::PointerMoved {
        position: LogicalPosition::new(point.0, point.1),
    });
}

fn click(a: &App, point: (f32, f32), button: PointerEventButton) -> Result<()> {
    let size = a.window().size();
    ensure(
        point.0 > 0. && point.1 > 0. && point.0 < size.width as f32 && point.1 < size.height as f32,
        "Posição virtual inválida para clique.",
    )?;
    let position = LogicalPosition::new(point.0, point.1);
    moved(a, point);
    a.window()
        .dispatch_event(WindowEvent::PointerPressed { position, button });
    a.window()
        .dispatch_event(WindowEvent::PointerReleased { position, button });
    Ok(())
}

fn target(a: &App, index: i32) -> Result<(f32, f32)> {
    let v: Vec<f32> = a.invoke_qa_preview_target(index).iter().collect();
    let [x, y]: [f32; 2] = v
        .try_into()
        .map_err(|_| "Alvo do compositor não foi medido.")?;
    Ok((x, y))
}

fn shell_target(a: &App, index: i32) -> (f32, f32) {
    (a.invoke_qa_s18_x(index), a.invoke_qa_s18_y(index))
}

fn expect_event<T: PartialEq + std::fmt::Debug>(
    rx: &Receiver<T>,
    expected: T,
    label: &str,
) -> Result<()> {
    let got = rx
        .try_recv()
        .map_err(|e| format!("{label}: evento ausente: {e}"))?;
    if got != expected {
        return Err(format!("{label}: esperado {expected:?}; recebido {got:?}.").into());
    }
    ensure(
        matches!(rx.try_recv(), Err(TryRecvError::Empty)),
        "Houve uma segunda rota de ação.",
    )
}

fn inset_check(a: &App, width: u32, height: u32) -> Result<()> {
    let v: Vec<f32> = a.invoke_qa_center_box(1).iter().collect();
    let [x, y, w, h]: [f32; 4] = v.try_into().map_err(|_| "Caixa do compositor ausente.")?;
    ensure(
        !a.window().is_visible()
            && a.get_qa_toolbar_valid()
            && x >= 0.
            && y >= 0.
            && w >= 180.
            && h > 0.
            && x + w <= width as f32 + 0.75
            && y + h <= height as f32 + 0.75,
        "Compositor ou controles fora da área útil da janela oculta.",
    )
}

fn frame(a: &App, frames: &mut Vec<Value>, name: &str, dim: (u32, u32)) -> Result<()> {
    ensure(!a.window().is_visible(), "Captura não pode mostrar janela.")?;
    ensure(
        snapshot_size(a, name)? == dim,
        "Dimensão inesperada da captura virtual.",
    )?;
    frames.push(json!({"name":name,"dimensions":[dim.0,dim.1]}));
    Ok(())
}

fn label_mode(a: &App, agent: bool) -> Result<()> {
    let label = a.get_qa_preview_mode_label();
    ensure(
        a.get_agent() == agent
            && if agent {
                label.contains("Agente") || label == "Pasta"
            } else {
                label == "Escolher pasta"
            },
        "O botão de modo não apresenta o modo atual.",
    )
}

fn source() -> WebSource {
    WebSource {
        url: PUBLIC.into(),
        title: "Ministério da Cultura".into(),
        domain: "gov.br".into(),
        authority: "oficial".into(),
        from_cache: false,
        fetched_at: None,
    }
}

fn put_cards(a: &App, cards: Vec<ArticleCard>) -> Result<()> {
    let before = a.get_turns();
    let mut turns = before.iter().collect::<Vec<_>>();
    let reply = turns
        .get_mut(1)
        .ok_or("Resposta de demonstração ausente.")?;
    reply.articles = ModelRc::new(VecModel::from(cards));
    a.set_turns(ModelRc::new(VecModel::from(turns)));
    Ok(())
}

fn cards(media: &[Option<Image>; 3], local_fallback: bool) -> Vec<ArticleCard> {
    [
        (
            "Cinema ao ar livre",
            "gov.br",
            "Portal do Ministério da Cultura, usado como exemplo de destino de uma fonte.",
            0,
        ),
        (
            "Tartarugas marinhas",
            "",
            "Tema ilustrativo. Nenhuma notícia nem página de referência foi atribuída.",
            -1,
        ),
        (
            "Trilhas e cachoeiras",
            "",
            "Tema ilustrativo. Nenhuma notícia nem página de referência foi atribuída.",
            -1,
        ),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (title, domain, summary, ref_idx))| {
        let image = if i == 0 && local_fallback {
            None
        } else {
            media[i].clone()
        };
        ArticleCard {
            title: title.into(),
            domain: domain.into(),
            summary: summary.into(),
            image: image.clone().unwrap_or_default(),
            has_image: image.is_some(),
            source_index: ref_idx,
        }
    })
    .collect()
}

fn verify_article_bridge(media: &[Option<Image>; 3]) -> Result<()> {
    let kinds = [PageKind::Landing, PageKind::List, PageKind::Unknown];
    let routes = [
        "https://example.org/qa/primeiro",
        "https://example.org/qa/segundo",
        "https://example.org/qa/terceiro",
    ];
    let sources = routes.map(|route| WebSource {
        url: route.into(),
        title: "Fonte sintética desta revisão".into(),
        domain: "example.org".into(),
        authority: "outro".into(),
        from_cache: false,
        fetched_at: None,
    });
    let mut proofs: [ArticleEvidence; 3] = std::array::from_fn(|i| {
        let link = SourceLink { turn: 1, source: i };
        ArticleEvidence {
            link,
            opened_url: routes[i],
            cited_url: Some(routes[i]),
            kind: kinds[i],
            title: "Título sintético do teste",
            publisher: None,
            summary: Some(SupportedSummary {
                text: "Trecho sintético usado só no teste do adaptador.",
                source: link,
            }),
            from_cache: false,
        }
    });
    ensure(
        crate::chat_preview_article_rows(1, &sources, &proofs, media).row_count() == 0,
        "Landing, lista ou tipo desconhecido foram promovidos a artigo.",
    )?;
    proofs
        .iter_mut()
        .for_each(|p| p.kind = PageKind::VerifiedArticle);
    let rows = crate::chat_preview_article_rows(1, &sources, &proofs, media);
    ensure(
        rows.row_count() == 3
            && (0..3).all(|i| {
                rows.row_data(i).is_some_and(|r| {
                    r.source_index == i as i32 && r.has_image == media[i].is_some()
                })
            }),
        "A projeção não preservou os três tokens e seus anexos locais.",
    )?;
    proofs[0].from_cache = true;
    proofs[1].cited_url = None;
    let rows = crate::chat_preview_article_rows(1, &sources, &proofs, media);
    ensure(
        rows.row_count() == 1 && rows.row_data(0).is_some_and(|r| r.source_index == 2),
        "Projeção aceitou divergência de cache ou abriu item não citado.",
    )?;
    Ok(())
}

fn assert_web_off_menu_neutral(a: &App) -> Result<()> {
    let rgb = |c: slint::Color| (c.red(), c.green(), c.blue());
    ensure(
        a.get_qa_research_toggle_fits()
            && a.get_qa_preview_web_label() == "Web: Desligada"
            && !a.get_qa_preview_web_active()
            && a.get_qa_preview_surface() == 2
            && rgb(a.get_qa_preview_web_border()) == (183, 193, 206)
            && rgb(a.get_qa_preview_web_off_option_border()) == (183, 193, 206),
        "Abrir o menu Web no estado Desligada deixou rótulo cortado ou falsa sinalização de ativação.",
    )?;
    Ok(())
}

fn controller_frame(
    a: &App,
    frames: &mut Vec<Value>,
    dim: (u32, u32),
    target_id: i32,
    surface: i32,
    name: &str,
) -> Result<()> {
    // Open only a compositor menu. Option actions remain uninvoked.
    // Changing composer height (e.g. Loop fields) invalidates hit geometry.
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;
    let hit = target(a, target_id)?;
    click(a, hit, PointerEventButton::Left)?;
    let got = a.get_qa_preview_surface();
    ensure(
        got == surface,
        &format!("{name}: alvo {target_id} em {hit:?}; menu esperado {surface}, ativo {got}."),
    )?;
    inset_check(a, dim.0, dim.1)?;
    if surface == 2 && a.get_internet_level() == 0 {
        let _ = paint(a)?;
        assert_web_off_menu_neutral(a)?;
    }
    frame(a, frames, name, dim)?;
    key(a, Key::Escape);
    ensure(
        a.get_qa_preview_surface() == 0,
        "Escape não fechou o menu da captura.",
    )
}

fn virtual_size(a: &App, dim: (u32, u32)) -> Result<()> {
    let size = LogicalSize::new(dim.0 as f32, dim.1 as f32);
    a.window().set_size(size);
    a.window().dispatch_event(WindowEvent::Resized { size });
    let shot = paint(a)?;
    ensure(
        (shot.width(), shot.height()) == dim,
        "O buffer lógico não acompanhou o tamanho pedido.",
    )
}

fn paint(a: &App) -> Result<slint::SharedPixelBuffer<slint::Rgba8Pixel>> {
    slint::platform::update_timers_and_animations();
    Ok(a.window().take_snapshot()?)
}

fn bounds(a: &App, part: i32) -> Result<[f32; 4]> {
    let v: Vec<f32> = a.invoke_qa_center_box(part).iter().collect();
    Ok(v.try_into()
        .map_err(|_| "Probe de geometria retornou uma caixa incompleta.")?)
}

fn dock_measure(a: &App, dim: (u32, u32), home: bool, case: &str) -> Result<Value> {
    let _ = paint(a)?;
    inset_check(a, dim.0, dim.1)?;
    let area = bounds(a, 0)?;
    let composer = bounds(a, 1)?;
    let title = bounds(a, 2)?;
    let shortcuts = bounds(a, 3)?;
    let footer = bounds(a, 5)?;
    let gap = a.get_qa_composer_footer_gap();
    let footer_gap = footer[1] - composer[1] - composer[3];
    let height_to_bottom = area[1] + area[3] - composer[1] - composer[3];
    ensure(
        a.get_qa_home_screen() == home
            && a.get_qa_composer_docked()
            && (!home || !a.get_qa_prompt_centered())
            && (0.0..=8.0).contains(&gap)
            && (gap - footer_gap).abs() < 1.
            && footer[3] > 0.
            && (footer[1] + footer[3] - area[1] - area[3]).abs() <= 1.5
            && footer[1] + footer[3] <= dim.1 as f32 + 0.75,
        &format!(
            "{case}: home={home}, gap={gap:.2}, eixo={area:?}, compositor={composer:?}, rodapé={footer:?}."
        ),
    )?;
    if home {
        ensure(
            title[3] > 0.
                && shortcuts[3] > 0.
                && title[1] + title[3] <= shortcuts[1] + 1.
                && shortcuts[1] + shortcuts[3] <= composer[1] + 1.
                && shortcuts[0] >= 0.
                && shortcuts[0] + shortcuts[2] <= dim.0 as f32 + 1.,
            &format!("{case}: saudação/atalhos colidem; H1={title:?}, atalhos={shortcuts:?}."),
        )?;
    }
    Ok(
        json!({"case":case,"logical_width":dim.0,"logical_height":dim.1,"home_screen":home,
        "composer_top":composer[1],"composer_height":composer[3],"footer_gap":gap,
        "workspace_bottom_to_composer_bottom":height_to_bottom,
        "greeting_height":title[3],"quick_actions_height":shortcuts[3]}),
    )
}

fn notice_measure(a: &App, case: &str, centered: bool, expected_lines: usize) -> Result<Value> {
    let _ = paint(a)?;
    a.set_qa_s18_center_revision(a.get_qa_s18_center_revision() + 1);
    let shot = paint(a)?;
    let axis = bounds(a, 0)?;
    let title = bounds(a, 2)?;
    let shortcuts = bounds(a, 3)?;
    let composer = bounds(a, 1)?;
    let raw: Vec<f32> = a.invoke_qa_note_box().iter().collect();
    let note: [f32; 4] = raw
        .try_into()
        .map_err(|_| "A nota não tem caixa medível.")?;
    ensure(
        a.get_qa_folder_link_note_active() == centered
            && axis[2] > 0.
            && note[2] > 0.
            && note[3] > 0.
            && note[0] >= axis[0] - 1.
            && note[0] + note[2] <= axis[0] + axis[2] + 1.
            && title[1] + title[3] <= note[1] + 1.
            && note[1] + note[3] <= shortcuts[1] + 1.
            && shortcuts[1] + shortcuts[3] <= composer[1] + 1.,
        &format!("{case}: caixa incompatível com saudação/atalhos. Eixo={axis:?}, nota={note:?}."),
    )?;
    if centered {
        ensure(
            (note[0] + note[2] / 2. - axis[0] - axis[2] / 2.).abs() <= 1.,
            &format!("{case}: a caixa da nota não está no eixo do Chat."),
        )?;
    }
    // Medir a tinta real, não inferir o alinhamento pela largura da caixa.
    // A faixa entre título e Biblioteca pega também uma eventual nota duplicada.
    let x0 = axis[0].floor().max(0.) as u32;
    let x1 = (axis[0] + axis[2]).ceil().min(shot.width() as f32) as u32;
    let y0 = (title[1] + title[3]).floor().max(0.) as u32;
    let y1 = shortcuts[1].ceil().min(shot.height() as f32) as u32;
    let mut lines: Vec<[u32; 4]> = Vec::new();
    let data = shot.as_bytes();
    let stride = shot.width() as usize * 4;
    for y in y0..y1 {
        let span = (x0..x1).filter(|x| {
            let offset = y as usize * stride + *x as usize * 4;
            let [r, g, b] = [data[offset], data[offset + 1], data[offset + 2]];
            r >= 200 && r.saturating_sub(g) >= 43 && g.saturating_sub(b) >= 18
        });
        let Some((left, right)) = span
            .map(|x| (x, x))
            .reduce(|(left, _), (_, right)| (left, right))
        else {
            continue;
        };
        if let Some(row) = lines.last_mut().filter(|row| y <= row[3] + 3) {
            row[0] = row[0].min(left);
            row[1] = row[1].max(right);
            row[3] = y;
        } else {
            lines.push([left, right, y, y]);
        }
    }
    ensure(
        lines.len() == expected_lines,
        &format!("{case}: {expected_lines} linhas esperadas, medição real {lines:?}."),
    )?;
    let axis_center = axis[0] + axis[2] / 2.;
    for row in &lines {
        let text_center = (row[0] + row[1] + 1) as f32 / 2.;
        ensure(
            if centered && expected_lines == 1 {
                (text_center - axis_center).abs() <= 5.
            } else {
                let left = if centered { note[0] } else { axis[0] };
                (row[0] as f32 - left).abs() <= 5.
            },
            &format!(
                "{case}: a tinta não está alinhada como solicitado; eixo={axis_center}, linha={row:?}."
            ),
        )?;
        ensure(
            row[0] as f32 >= note[0] - 1.
                && row[1] as f32 <= note[0] + note[2] + 1.
                && row[2] as f32 >= note[1] - 1.
                && row[3] as f32 <= note[1] + note[3] + 1.,
            &format!("{case}: tinta fora da caixa medida."),
        )?;
    }
    Ok(json!({
        "case":case,"viewport":[shot.width(),shot.height()],"centered":centered,
        "axis_center_x":axis_center,"notice_box":note,"composer_y":composer[1],"ink_bounds_left_right_top_bottom":lines
    }))
}

fn type_virtual(a: &App, text: &str) {
    for ch in text.chars() {
        let text: SharedString = ch.to_string().into();
        a.window()
            .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        a.window().dispatch_event(WindowEvent::KeyReleased { text });
    }
}

fn slash_pixels(a: &App) -> Result<Vec<u8>> {
    let shot = paint(a)?;
    let [x, y, w, _] = bounds(a, 1)?;
    let stride = shot.width() as usize * 4;
    let x0 = (x + 14.) as usize * 4;
    let x1 = (x + w - 14.) as usize * 4;
    let y0 = (y - 72.).max(0.) as usize;
    let y1 = (y - 14.).max(0.) as usize;
    ensure(
        x1 <= stride && x1 > x0 && y1 > y0 && y1 < shot.height() as usize,
        "Área de medição Slash inválida.",
    )?;
    let mut rows = Vec::with_capacity((y1 - y0) * (x1 - x0));
    for i in y0..y1 {
        rows.extend_from_slice(&shot.as_bytes()[i * stride + x0..i * stride + x1]);
    }
    Ok(rows)
}

fn model_spy_idle(spy: &TcpListener) -> Result<()> {
    match spy.accept() {
        Err(error) if error.kind() == ErrorKind::WouldBlock => Ok(()),
        Err(error) => Err(error.into()),
        Ok(_) => Err("Uma ação de configuração chegou à porta espiã do motor.".into()),
    }
}

fn home_idle(a: &App, state: &State, spy: &TcpListener, case: &str) -> Result<()> {
    ensure(
        !a.get_busy()
            && !a.get_working()
            && !a.get_task_research_active()
            && state.worker.is_none()
            && !state.task_running
            && state.current_task.is_none()
            && state.file.is_none()
            && state.history.is_empty()
            && state.review.is_none()
            && state.session.web.panel_rows().is_empty()
            && !state.session.web.is_autonomous()
            && !state.session.enabled(),
        &format!("{case}: configurações iniciaram turno, acesso ou permissão."),
    )?;
    model_spy_idle(spy)
}

fn blank_submit_checks(
    a: &App,
    state: &mut State,
    actions: &Receiver<String>,
    spy: &TcpListener,
) -> Result<()> {
    ensure(
        a.get_online() && !a.get_image_attached() && state.image.is_none(),
        "Teste de envio vazio precisa do motor logicamente disponível e sem imagem.",
    )?;
    for draft in ["", " \t \u{a0} "] {
        a.set_draft(draft.into());
        a.invoke_qa_focus_prompt();
        let _ = paint(a)?;
        ensure(
            a.invoke_qa_prompt_action_matches("Enviar".into(), false, false),
            "Enviar ficou habilitado sem conteúdo nem imagem.",
        )?;
        key(a, Key::Return);
        ensure(
            matches!(actions.try_recv(), Err(TryRecvError::Empty)),
            "Enter em rascunho vazio produziu uma ação.",
        )?;
        click(a, target(a, 3)?, PointerEventButton::Left)?;
        ensure(
            matches!(actions.try_recv(), Err(TryRecvError::Empty)),
            "Clique em Enviar desabilitado produziu uma ação.",
        )?;
        state.action(a, "send")?;
        home_idle(a, state, spy, "reducer Enviar vazio")?;
    }
    a.set_draft("".into());
    Ok(())
}

pub(crate) fn run(a: &App, mut state: State) -> Result<()> {
    let root = Path::new(&std::env::var_os(FIXTURE).ok_or(FIXTURE)?).canonicalize()?;
    let captures = root.join("captures").canonicalize()?;
    let assets = root.join("assets").canonicalize()?;
    ensure(
        state.root.canonicalize()? == root
            && captures.parent() == Some(root.as_path())
            && assets.parent() == Some(root.as_path())
            && std::env::current_dir()?.canonicalize()? == captures
            && !engine::config(&root).exists()
            && !root.join("bin/basalt.exe").exists()
            && state.testing
            && state.history.is_empty()
            && state.file.is_none()
            && !a.window().is_visible(),
        "O preview requer fixture descartável sem perfil, worker ou histórico.",
    )?;
    let media = [
        asset(&assets, "Gume-preview-cinema.png")?,
        asset(&assets, "Gume-preview-tartaruga.png")?,
        asset(&assets, "Gume-preview-cachoeira.png")?,
    ];
    let asset_count = media.iter().filter(|i| i.is_some()).count();
    verify_article_bridge(&media)?;
    // An isolated loopback port accepts no inference and never forwards traffic.
    let model_spy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    model_spy.set_nonblocking(true)?;
    let endpoint = format!("http://127.0.0.1:{}/v1", model_spy.local_addr()?.port());
    state.session.engine = engine::EngineProfile::new(
        engine::EngineKind::Custom,
        Some(&endpoint),
        Some("qa-home-no-model"),
        Some(4096),
    )?;
    let (action_tx, actions) = mpsc::channel();
    a.on_action(move |name| {
        let _ = action_tx.send(name.to_string());
    });
    let (manage_tx, manage) = mpsc::channel();
    a.on_manage(move |row| {
        let _ = manage_tx.send(row);
    });
    let (open_tx, opened) = mpsc::channel();
    a.on_open_index(move |row| {
        let _ = open_tx.send(row);
    });
    let (source_tx, sources) = mpsc::channel();
    a.on_open_source(move |turn, index| {
        let _ = source_tx.send((turn, index));
    });
    let (panel_source_tx, panel_sources) = mpsc::channel();
    a.on_open_research_source(move |index| {
        let _ = panel_source_tx.send(index);
    });
    let revealed = Rc::new(RefCell::new(BTreeMap::<i32, bool>::new()));
    let seen = revealed.clone();
    a.on_qa_preview_history_reveal(move |row, value| {
        seen.borrow_mut().insert(row, value);
    });
    let measured = Rc::new(RefCell::new(BTreeMap::<(i32, i32), (bool, bool)>::new()));
    let seen = measured.clone();
    a.on_qa_preview_card(move |turn, index, img, link| {
        seen.borrow_mut().insert((turn, index), (img, link));
    });
    let card_hits = Rc::new(RefCell::new(BTreeMap::<(i32, i32), (f32, f32)>::new()));
    let seen = card_hits.clone();
    a.on_qa_preview_card_hit(move |turn, index, x, y| {
        seen.borrow_mut().insert((turn, index), (x, y));
    });

    let home_cells = Rc::new(RefCell::new(BTreeMap::<i32, (f32, f32, bool)>::new()));
    let seen = home_cells.clone();
    a.on_qa_s18_home_cell(move |index, x, y, w, h, fits| {
        seen.borrow_mut()
            .insert(index, (x + w / 2., y + h / 2., fits));
    });

    let mut frames = Vec::new();
    a.set_app_window_title("Gume · Prévia de interface".into());
    a.set_sidebar_project_name("Projeto de exemplo".into());
    a.set_sidebar_project_hover_path("".into());
    a.set_project("".into());
    a.set_titles(ModelRc::new(VecModel::from(vec![SharedString::from(
        TITLE,
    )])));
    a.set_pins(ModelRc::new(VecModel::from(vec![false])));

    a.set_online(true); // Visual somente, com endpoint restrito ao spy local.
    a.set_note("".into());
    ensure(
        !a.get_image_attached() && state.image.is_none(),
        "A tela inicial não pode inventar um anexo.",
    )?;
    let wide = (1120, 740);
    a.window()
        .set_size(LogicalSize::new(wide.0 as f32, wide.1 as f32));
    label_mode(a, false)?;
    inset_check(a, wide.0, wide.1)?;
    frame(a, &mut frames, "00-chat-vazio.png", wide)?;
    let mut dock = vec![dock_measure(a, wide, true, "chat-vazio-1120")?];
    let preferred = (1284, 888);
    virtual_size(a, preferred)?;
    dock.push(dock_measure(a, preferred, true, "chat-vazio-1284")?);
    frame(a, &mut frames, "20-dock-chat-vazio-1284.png", preferred)?;
    let blank_top = bounds(a, 1)?[1];
    let typed = "Rascunho de exemplo, sem enviar.";
    a.invoke_qa_focus_prompt();
    type_virtual(a, typed);
    ensure(
        a.get_draft() == typed
            && a.get_turns().row_count() == 0
            && matches!(actions.try_recv(), Err(TryRecvError::Empty)),
        "Digitação da fixture enviou ou alterou o rascunho.",
    )?;
    dock.push(dock_measure(a, preferred, true, "chat-digitando-1284")?);
    ensure(
        (bounds(a, 1)?[1] - blank_top).abs() <= 1.,
        "O compositor se deslocou ao digitar na tela vazia.",
    )?;
    frame(a, &mut frames, "21-dock-chat-digitando-1284.png", preferred)?;
    a.set_draft("".into());
    let compact = (760, 560);
    virtual_size(a, compact)?;
    dock.push(dock_measure(a, compact, true, "chat-vazio-760")?);
    frame(a, &mut frames, "22-dock-chat-vazio-760.png", compact)?;

    a.invoke_qa_focus_prompt();
    type_virtual(a, "/");
    state.on(a, Event::DraftChanged)?;
    ensure(
        a.get_draft() == "/" && a.get_slash_suggestions().row_count() > 3,
        "As sugestões Slash não abriram.",
    )?;
    dock.push(dock_measure(a, compact, true, "chat-slash-760")?);
    frame(a, &mut frames, "23-dock-chat-slash-760.png", compact)?;
    let before = slash_pixels(a)?;
    let [x, y, w, _] = bounds(a, 1)?;
    a.window().dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(x + w * 0.34, y - 24.0),
        delta_x: 0.,
        delta_y: -105.,
    });
    let after = slash_pixels(a)?;
    let scrolled_pixels = before
        .as_chunks::<4>()
        .0
        .iter()
        .zip(after.as_chunks::<4>().0)
        .filter(|(a, b)| a != b)
        .count();
    ensure(
        scrolled_pixels > 50 && a.get_draft() == "/" && state.worker.is_none(),
        &format!("Rolagem Slash não moveu as sugestões (pixels: {scrolled_pixels})."),
    )?;
    click(a, target(a, 1)?, PointerEventButton::Left)?;
    ensure(
        a.get_qa_preview_surface() == 2 && a.get_draft() == "/",
        "Abrir Pesquisa sobre sugestões perdeu o rascunho ou o menu.",
    )?;
    dock.push(dock_measure(a, compact, true, "chat-slash-e-menu-760")?);
    assert_web_off_menu_neutral(a)?;
    frame(a, &mut frames, "24-dock-chat-slash-e-menu-760.png", compact)?;
    key(a, Key::Escape);
    ensure(
        a.get_qa_preview_surface() == 0 && a.get_draft() == "/",
        "Escape não fechou menu preservando rascunho Slash.",
    )?;
    a.set_draft("".into());
    state.on(a, Event::DraftChanged)?;
    virtual_size(a, wide)?;
    // Save the validated synthetic visual frames independently of the later input assertions.
    state.history = vec![PROMPT.into(), ANSWER.into()];
    state.timestamps = vec![None, None];
    state.sources = vec![vec![source()]];
    state.display(a, None);
    a.set_note(LABEL.into());
    put_cards(a, cards(&media, false))?;
    frame(a, &mut frames, "00a-visual-cartoes-largo.png", wide)?;
    let small = (760, 560);
    a.window()
        .set_size(LogicalSize::new(small.0 as f32, small.1 as f32));
    put_cards(a, cards(&media, true))?;
    inset_check(a, small.0, small.1)?;
    frame(a, &mut frames, "00b-visual-sem-foto.png", small)?;
    state.history.clear();
    state.timestamps.clear();
    state.sources.clear();
    state.display(a, None);
    a.set_note("".into());
    a.window()
        .set_size(LogicalSize::new(wide.0 as f32, wide.1 as f32));
    a.invoke_qa_focus_prompt();
    a.window().dispatch_event(WindowEvent::Resized {
        size: LogicalSize::new(wide.0 as f32, wide.1 as f32),
    });
    slint::platform::update_timers_and_animations();
    // A resize changes geometry lazily. Paint to a throw-away software buffer before hit testing.
    let buffer = a.window().take_snapshot()?;
    ensure(
        (buffer.width(), buffer.height()) == wide,
        "O buffer largo ainda não refletiu o redimensionamento lógico.",
    )?;
    drop(buffer);

    for idx in [1, 2, 0] {
        let target = shell_target(a, idx);
        click(a, target, PointerEventButton::Left)?;
        ensure(
            a.get_conversation_view() == idx,
            &format!(
                "Aba clicada {idx}, selecionada {}, posição virtual {target:?}.",
                a.get_conversation_view()
            ),
        )?;
    }
    // The row is selected by a virtual pointer. A native context menu is never launched.
    let row_menu = (
        a.get_qa_history_menu_center_x(),
        a.get_qa_history_menu_center_y(),
    );
    let row = (row_menu.0 - 38., row_menu.1);
    let neutral = shell_target(a, 0);
    moved(a, neutral);
    ensure(
        !revealed.borrow().get(&0).copied().unwrap_or(false),
        "Reticências visíveis sem foco/hover.",
    )?;
    moved(a, row);
    ensure(
        revealed.borrow().get(&0) == Some(&true),
        "Hover não revelou reticências da conversa.",
    )?;
    // Hover alone must disappear when the pointer exits without accumulating keyboard focus.
    a.window().dispatch_event(WindowEvent::PointerExited);
    slint::platform::update_timers_and_animations();
    ensure(
        !revealed.borrow().get(&0).copied().unwrap_or(false),
        "Reticências não recolheram ao sair de um hover sem clique.",
    )?;
    click(a, row_menu, PointerEventButton::Left)?;
    expect_event(&manage, 0, "Reticências")?;
    click(a, row, PointerEventButton::Right)?;
    expect_event(&manage, 0, "Menu contextual")?;
    a.window().dispatch_event(WindowEvent::PointerExited);
    slint::platform::update_timers_and_animations();
    ensure(
        revealed.borrow().get(&0) == Some(&true),
        "Reticências sumiram apesar de o foco continuar na ação.",
    )?;
    a.invoke_qa_focus_prompt();
    slint::platform::update_timers_and_animations();
    ensure(
        a.get_qa_prompt_focused(),
        "O compositor não recebeu o foco.",
    )?;
    ensure(
        !revealed.borrow().get(&0).copied().unwrap_or(false),
        "Reticências ainda reveladas depois de sair com mouse e transferir foco ao compositor.",
    )?;
    for _ in 0..96 {
        if revealed.borrow().get(&0) == Some(&true) {
            break;
        }
        key(a, Key::Tab);
    }
    ensure(
        revealed.borrow().get(&0) == Some(&true),
        "Tab não alcançou a ação do histórico.",
    )?;
    key(a, Key::Return);
    if let Ok(row) = opened.try_recv() {
        ensure(
            row == 0 && matches!(manage.try_recv(), Err(TryRecvError::Empty)),
            "Ativar o título pela tecla gerou duas rotas.",
        )?;
        key(a, Key::Tab);
        key(a, Key::Return);
    }
    expect_event(&manage, 0, "Reticências por teclado")?;
    a.invoke_qa_focus_prompt();
    let sidebar = a.get_qa_s18_sidebar_width();
    click(a, shell_target(a, 6), PointerEventButton::Left)?;
    ensure(
        a.get_qa_s18_sidebar_width() + 30. < sidebar,
        "Barra lateral não recolheu.",
    )?;
    click(a, shell_target(a, 6), PointerEventButton::Left)?;
    ensure(
        (a.get_qa_s18_sidebar_width() - sidebar).abs() < 1.,
        "Barra lateral não foi restaurada.",
    )?;

    // Dropdowns and focus use actual key/pointer dispatch. No reducers that spawn jobs are sent.
    for (target_id, surface) in [(0, 1), (1, 2)] {
        click(a, target(a, target_id)?, PointerEventButton::Left)?;
        ensure(
            a.get_qa_preview_surface() == surface,
            "Superfície do compositor incorreta.",
        )?;
        key(a, Key::Escape);
        ensure(
            a.get_qa_preview_surface() == 0,
            "Escape não fechou a superfície.",
        )?;
    }
    a.set_note("".into());
    ensure(
        [2, 7, 8]
            .into_iter()
            .all(|index| target(a, index).is_ok_and(|(x, y)| x < 0. && y < 0.)),
        "O Chat não deve exibir Ajustes vazio, Plano ou Loop.",
    )?;
    click(a, target(a, 6)?, PointerEventButton::Left)?;
    expect_event(&actions, "effort-next".to_owned(), "Esforço direto no Chat")?;
    frame(a, &mut frames, "07-chat-controles-diretos.png", wide)?;
    controller_frame(a, &mut frames, wide, 1, 2, "08-pesquisa-web-opcoes.png")?;
    controller_frame(
        a,
        &mut frames,
        wide,
        0,
        1,
        "09-chat-anexos-e-biblioteca.png",
    )?;

    // Independently exercise real UI callbacks and the same reducers as production.
    blank_submit_checks(a, &mut state, &actions, &model_spy)?;
    // R10: do not offer an action here that the Chat reducer will reject.
    a.set_draft("/lo".into());
    state.on(a, Event::DraftChanged)?;
    ensure(
        !a.get_slash_suggestions()
            .iter()
            .any(|row| row.value == "/loop"),
        "O Chat voltou a sugerir /loop, que só funciona no Agente com pasta.",
    )?;
    a.set_draft("/loop".into());
    let blocked = state
        .action(a, "send")
        .expect_err("/loop em Chat não pode iniciar nem configurar Loop");
    ensure(
        blocked.to_string() == "Ative Agente e escolha um projeto"
            && !a.get_agent()
            && !a.get_looping()
            && a.get_draft() == "/loop",
        "Chat alterou rascunho/modo ou perdeu o motivo de bloqueio do Loop digitado manualmente.",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Chat /loop bloqueado antes de qualquer trabalho",
    )?;
    a.set_draft("".into());
    state.on(a, Event::DraftChanged)?;
    let _ = paint(a)?;
    a.set_qa_s18_home_revision(17);
    let _ = paint(a)?;
    let (library_x, library_y, fits) = {
        let m = home_cells.borrow();
        ensure(
            m.len() == 1,
            &format!(
                "Saudação tem {} atalhos; só Biblioteca é permitido.",
                m.len()
            ),
        )?;
        *m.get(&0)
            .ok_or("Biblioteca não foi medida como atalho da saudação.")?
    };
    ensure(fits, "Rótulo do atalho Biblioteca está cortado.")?;
    for draft in ["Rascunho já digitado no Chat, não enviar.", ""] {
        a.set_draft(draft.into());
        let _ = paint(a)?;
        click(a, (library_x, library_y), PointerEventButton::Left)?;
        expect_event(
            &actions,
            "command-library".to_owned(),
            "Único atalho Biblioteca",
        )?;
        state.action(a, "command-library")?;
        ensure(
            a.get_page() == 8 && !a.get_agent() && a.get_draft() == draft,
            "REGRESSÃO: Biblioteca não abriu inventário local ou alterou modo/rascunho.",
        )?;
        home_idle(a, &state, &model_spy, "Biblioteca aberta sem executar")?;
        key(a, Key::Escape);
        expect_event(&actions, "reject".to_owned(), "Escape fecha Biblioteca")?;
        state.action(a, "reject")?;
        ensure(
            a.get_page() == 0 && !a.get_agent() && a.get_draft() == draft,
            "REGRESSÃO: fechar Biblioteca perdeu modo ou rascunho.",
        )?;
        home_idle(a, &state, &model_spy, "Biblioteca fechada sem executar")?;
    }
    a.set_draft("".into());
    let _ = paint(a)?;

    let old_folder = state.folder.clone();
    virtual_size(a, preferred)?;
    label_mode(a, false)?;
    ensure(
        a.get_qa_toolbar_valid(),
        "Rótulo Escolher pasta não cabe no compositor largo.",
    )?;
    frame(
        a,
        &mut frames,
        "27-chat-pasta-do-agente-1284.png",
        preferred,
    )?;
    virtual_size(a, compact)?;
    label_mode(a, false)?;
    ensure(
        a.get_qa_toolbar_valid(),
        "Rótulo Escolher pasta não cabe no compositor estreito.",
    )?;
    frame(a, &mut frames, "28-chat-pasta-do-agente-760.png", compact)?;
    let cancel_note = a.get_note();
    let cancel_generation = state.generation;
    let _ = paint(a)?;
    click(a, target(a, 9)?, PointerEventButton::Left)?;
    expect_event(
        &actions,
        "command-project".to_owned(),
        "Escolher pasta emite só a intenção de selecionar",
    )?;
    ensure(
        !a.get_agent() && state.folder == old_folder && a.get_draft().is_empty(),
        "Abrir o seletor mudou a conversa antes de uma escolha.",
    )?;
    state.apply_folder_choice(a, None)?;
    ensure(
        !a.get_agent()
            && state.folder == old_folder
            && a.get_draft().is_empty()
            && a.get_note() == cancel_note
            && state.generation == cancel_generation,
        "Cancelar uma seleção no Chat vazio alterou modo, pasta, texto ou aviso.",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Abrir Escolher pasta e cancelar vazio",
    )?;
    virtual_size(a, wide)?;

    let folder_draft = "Rascunho antes de decidir a pasta, ainda não enviado.";
    a.set_draft("  ".into());
    ensure(
        !state.folder_change_allowed(a),
        "Espaços ainda são um rascunho no bloqueio da pasta.",
    )?;
    a.set_draft(folder_draft.into());
    ensure(
        !state.folder_change_allowed(a),
        "Pré-verificação do seletor não bloqueou o rascunho.",
    )?;
    let _ = paint(a)?;
    click(a, target(a, 9)?, PointerEventButton::Left)?;
    expect_event(
        &actions,
        "command-project".to_owned(),
        "Abrir pasta não inicia Agente",
    )?;
    ensure(
        !a.get_agent() && state.folder == old_folder && a.get_draft() == folder_draft,
        "A rota de abrir pasta alterou o modo antes da escolha.",
    )?;
    state.apply_folder_choice(a, None)?;
    ensure(
        !a.get_agent() && state.folder == old_folder && a.get_draft() == folder_draft,
        "Cancelar seletor alterou modo, pasta ou rascunho.",
    )?;
    home_idle(a, &state, &model_spy, "Cancelamento de pasta")?;
    let projects = state.root.join("projetos").canonicalize()?;
    ensure(
        projects.parent() == Some(root.as_path()),
        "Pasta de teste escapou da fixture.",
    )?;
    let chosen = projects.join("Projeto de exemplo");
    fs::create_dir_all(&chosen)?;
    state.apply_folder_choice(a, Some(chosen.clone()))?;
    ensure(
        !a.get_agent() && state.folder == old_folder && a.get_draft() == folder_draft,
        "REGRESSÃO: escolher pasta com rascunho descartou texto ou mudou o contexto.",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Candidato de pasta bloqueado pelo rascunho",
    )?;
    virtual_size(a, preferred)?;
    ensure(
        a.get_note().contains("rascunho ou anexo"),
        "O bloqueio real não mostrou sua nota comum.",
    )?;
    let mut notice_geometry = vec![notice_measure(
        a,
        "bloqueio-real-alinhamento-padrao",
        false,
        1,
    )?];
    virtual_size(a, wide)?;
    a.set_draft("".into());
    ensure(
        state.folder_change_allowed(a),
        "Seletor continuou bloqueado após limpar o rascunho.",
    )?;
    state.apply_folder_choice(a, Some(chosen.clone()))?;
    ensure(
        a.get_agent() && state.folder == chosen && a.get_draft().is_empty(),
        "Escolha explícita após limpar deve vincular e entrar em Agente.",
    )?;
    home_idle(a, &state, &model_spy, "Escolha explícita de pasta")?;
    let selection_note = a.get_note();
    ensure(
        selection_note
            == "Pasta vinculada, sem autorizar alterações. Auto local desligado. Volte em Ajustes → Só Chat."
            && !a.get_auto_approve()
            && a.get_internet_level() == 0
            && state.session.internet_level() == InternetLevel::Off,
        "Escolher pasta não explicou a transição e os limites ou habilitou uma permissão.",
    )?;
    // Alias só para exibição da captura: a pasta escolhida acima continua no State.
    a.set_sidebar_project_name("Projeto de exemplo".into());
    a.set_sidebar_project_hover_path("".into());
    a.set_project("Projeto de exemplo".into());
    virtual_size(a, preferred)?;
    notice_geometry.push(notice_measure(a, "vinculo-real-1284", true, 1)?);
    frame(
        a,
        &mut frames,
        "29-agente-pasta-vinculada-1284.png",
        preferred,
    )?;
    controller_frame(
        a,
        &mut frames,
        preferred,
        2,
        3,
        "30-agente-ajustes-so-chat-1284.png",
    )?;
    virtual_size(a, compact)?;
    notice_geometry.push(notice_measure(a, "vinculo-real-760", true, 1)?);
    frame(a, &mut frames, "31-agente-pasta-vinculada-760.png", compact)?;
    ensure(
        a.get_note() == selection_note && a.get_qa_toolbar_valid(),
        "Em 760, o estado de pasta vinculada mudou ou os controles saíram da área.",
    )?;
    let longer = format!("{selection_note} Use o Chat se quiser conversar sem acessar o projeto.");
    a.set_folder_link_note(longer.clone().into());
    a.set_note(longer.into());
    notice_geometry.push(notice_measure(a, "vinculo-longo-quebra-em-760", true, 2)?);
    frame(a, &mut frames, "33-aviso-longo-sintetico-760.png", compact)?;
    a.set_note("Diagnóstico comum: nenhuma ação local foi executada.".into());
    notice_geometry.push(notice_measure(a, "substitui-sem-empilhar-760", false, 1)?);
    ensure(
        a.get_agent() && state.folder == chosen,
        "Trocar apenas a nota de teste alterou o contexto.",
    )?;
    home_idle(a, &state, &model_spy, "Troca da nota não inicia nada")?;
    a.set_note("".into());
    ensure(
        !a.get_qa_folder_link_note_active(),
        "Metadado antigo manteve um aviso de pasta visível.",
    )?;
    virtual_size(a, preferred)?;
    frame(a, &mut frames, "26-home-agente-limpo-1284.png", preferred)?;
    virtual_size(a, wide)?;

    // Seed only synthetic grants, then compare cancel, guard and explicit context transition.
    state.session.select_auto_research();
    a.set_internet_level(3);
    let revoked_plan = auto_policy::suggest(QUERY).ok_or("Plano de revogação indisponível.")?;
    let new_turn = web::Turn::new(root.clone());
    new_turn.activate(revoked_plan, InternetLevel::Fast)?;
    state.session.web = new_turn;
    state.session.set(true);
    a.set_auto_approve(true);
    ensure(
        state.session.web.is_autonomous() && state.session.enabled(),
        "Fixture não armou suas duas permissões de teste.",
    )?;
    a.set_draft(folder_draft.into());
    state.action(a, "command-library")?;
    ensure(
        a.get_page() == 8
            && a.get_agent()
            && state.folder == chosen
            && a.get_draft() == folder_draft
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Biblioteca com permissões vigentes alterou o contexto, os grants ou iniciou tarefa.",
    )?;
    key(a, Key::Escape);
    expect_event(
        &actions,
        "reject".to_owned(),
        "Escape fecha Biblioteca em Agente",
    )?;
    state.action(a, "reject")?;
    ensure(
        a.get_page() == 0
            && a.get_agent()
            && state.folder == chosen
            && a.get_draft() == folder_draft
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Fechar Biblioteca com grants vigentes alterou o estado de origem.",
    )?;
    model_spy_idle(&model_spy)?;
    let _ = paint(a)?;
    click(a, target(a, 9)?, PointerEventButton::Left)?;
    expect_event(
        &actions,
        "command-project".to_owned(),
        "Trocar pasta com rascunho em Agente",
    )?;
    state.apply_folder_choice(a, None)?;
    ensure(
        a.get_agent()
            && state.folder == chosen
            && a.get_draft() == folder_draft
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Cancelar troca alterou a conversa de origem ou disparou trabalho.",
    )?;
    model_spy_idle(&model_spy)?;
    let other = projects.join("qa-outra-pasta-escolhida");
    fs::create_dir_all(&other)?;
    state.apply_folder_choice(a, Some(other.clone()))?;
    ensure(
        a.get_agent()
            && state.folder == chosen
            && a.get_draft() == folder_draft
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Troca com texto não bloqueou ou transportou autorização.",
    )?;
    model_spy_idle(&model_spy)?;

    let fixture_history = root.join("historico");
    fs::create_dir_all(&fixture_history)?;
    ensure(
        fixture_history.canonicalize()?.parent() == Some(root.as_path()),
        "O histórico sintético escapou da fixture.",
    )?;
    let conversation = fixture_history.join(format!("qa-vinculo-{}.json", std::process::id()));
    let bytes = serde_json::to_vec(
        &json!({"workspace_dir":other,"title":"Conversa sintética de outra pasta",
        "messages":["Pergunta sintética.","Resposta sintética."]}),
    )?;
    crate::history::save(&root, &conversation, None, &bytes)?;
    state.change(a, Some(conversation))?;
    ensure(
        state.folder == chosen
            && state.file.is_none()
            && a.get_draft() == folder_draft
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Abrir conversa de outra pasta não respeitou o rascunho e contexto atuais.",
    )?;
    model_spy_idle(&model_spy)?;

    a.set_draft("".into());
    let synthetic_attachment = Path::new(&std::env::var_os(FIXTURE).ok_or(FIXTURE)?)
        .join("projetos")
        .join(format!("qa-attachment-{}.png", std::process::id()));
    let mut enc = png::Encoder::new(fs::File::create(&synthetic_attachment)?, 32, 32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header()?;
    writer.write_image_data(&[128; 32 * 32 * 3])?;
    writer.finish()?;
    state.image = Some(std::sync::Arc::new(crate::vision::Selected::open(
        &synthetic_attachment,
    )?));
    a.set_image_attached(true);
    ensure(
        !state.folder_change_allowed(a),
        "Pré-verificação não bloqueou o anexo.",
    )?;
    state.apply_folder_choice(a, Some(other.clone()))?;
    ensure(
        state.folder == chosen
            && state.image.is_some()
            && a.get_image_attached()
            && state.session.web.is_autonomous()
            && state.session.enabled()
            && state.worker.is_none(),
        "Troca com anexo não bloqueou ou alterou contexto ativo.",
    )?;
    state.clear_image(a);
    model_spy_idle(&model_spy)?;

    state.apply_folder_choice(a, Some(other.clone()))?;
    ensure(
        a.get_agent()
            && state.folder == other
            && a.get_draft().is_empty()
            && !state.session.web.is_autonomous()
            && !state.session.enabled()
            && !a.get_auto_approve()
            && a.get_internet_level() == 0
            && state.session.internet_level() == InternetLevel::Off,
        "Troca após limpeza explícita herdou permissão ou não vinculou o destino.",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Nova pasta não herda nem transporta autorização",
    )?;
    a.set_sidebar_project_name("Projeto de exemplo".into());
    a.set_sidebar_project_hover_path("".into());
    a.set_project("Projeto de exemplo".into());
    virtual_size(a, compact)?;
    a.set_draft(folder_draft.into());
    let _ = paint(a)?;
    click(a, target(a, 2)?, PointerEventButton::Left)?;
    ensure(
        a.get_agent()
            && a.get_qa_preview_surface() == 3
            && a.get_draft() == folder_draft
            && matches!(actions.try_recv(), Err(TryRecvError::Empty)),
        "Abrir Ajustes atuou antes da escolha explícita de Só Chat.",
    )?;
    home_idle(a, &state, &model_spy, "Ajustes aberto sem tarefa")?;
    key(a, Key::Return);
    expect_event(
        &actions,
        "chat-mode".to_owned(),
        "Ajustes → Só Chat por teclado",
    )?;
    ensure(
        a.get_agent() && a.get_qa_preview_surface() == 0 && state.folder == other,
        "O clique ou o teclado mudou modo ou pasta antes do reducer.",
    )?;
    state.action(a, "chat-mode")?;
    label_mode(a, false)?;
    ensure(
        a.get_note().is_empty() && !a.get_qa_folder_link_note_active(),
        "Só Chat preservou indevidamente o aviso já concluído.",
    )?;
    ensure(
        state.folder == other
            && a.get_draft() == folder_draft
            && !a.get_auto_approve()
            && a.get_internet_level() == 0
            && state.session.internet_level() == InternetLevel::Off,
        "Só Chat não preservou o rascunho e a pasta lembrada ou concedeu permissão.",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Só Chat explícito, nenhum transporte",
    )?;
    a.set_draft("".into());
    virtual_size(a, preferred)?;
    frame(a, &mut frames, "32-chat-sem-acesso-1284.png", preferred)?;
    virtual_size(a, wide)?;
    a.set_online(true);

    for (tabs, action, index, level) in [
        (1, "internet-auto", 3, InternetLevel::Off),
        (2, "internet-fast", 1, InternetLevel::Fast),
        (3, "internet-deep", 2, InternetLevel::Deep),
        (0, "internet-off", 0, InternetLevel::Off),
    ] {
        let _ = paint(a)?;
        click(a, target(a, 1)?, PointerEventButton::Left)?;
        let _ = paint(a)?;
        for _ in 0..tabs {
            key(a, Key::Tab);
        }
        key(a, Key::Return);
        expect_event(&actions, action.to_owned(), "Opção Web por teclado")?;
        state.action(a, action)?;
        ensure(
            a.get_internet_level() == index && state.session.internet_level() == level,
            &format!("Configuração Web {action} divergiu do modo esperado."),
        )?;
        home_idle(a, &state, &model_spy, action)?;
    }

    a.set_missing(true);
    state.action(a, "agent-mode")?;
    label_mode(a, false)?;
    a.set_missing(false);
    state.action(a, "agent-mode")?;
    label_mode(a, true)?;
    a.set_online(true);
    blank_submit_checks(a, &mut state, &actions, &model_spy)?;
    a.set_draft("/lo".into());
    state.on(a, Event::DraftChanged)?;
    ensure(
        a.get_slash_suggestions()
            .iter()
            .any(|row| row.value == "/loop"),
        "Filtro removeu /loop também do Agente elegível.",
    )?;
    a.set_draft("".into());
    state.on(a, Event::DraftChanged)?;
    let _ = paint(a)?;
    click(a, target(a, 8)?, PointerEventButton::Left)?;
    expect_event(&actions, "loop".to_owned(), "Botão Loop configura")?;
    state.action(a, "loop")?;
    ensure(
        a.get_looping() && !a.get_plan(),
        "Botão Loop não preservou o estado de configuração.",
    )?;
    home_idle(a, &state, &model_spy, "Loop configurado sem envio")?;
    a.set_draft("Objetivo sintético que não será executado".into());
    a.invoke_qa_focus_prompt();
    let _ = paint(a)?;
    ensure(
        a.invoke_qa_prompt_action_matches("Enviar".into(), true, true),
        "Loop configurado deixou de exigir um Enviar explícito.",
    )?;
    home_idle(a, &state, &model_spy, "Loop aguarda ação explícita")?;
    key(a, Key::Return);
    expect_event(
        &actions,
        "send".to_owned(),
        "Loop só sinaliza início mediante Enviar",
    )?;
    home_idle(
        a,
        &state,
        &model_spy,
        "Pedido de Loop interceptado sem execução",
    )?;
    a.set_draft("".into());
    state.action(a, "loop")?;
    ensure(
        !a.get_looping(),
        "Sair do estado de configuração do Loop não funcionou.",
    )?;
    state.action(a, "command-loop")?;
    ensure(
        a.get_looping(),
        "Comando legado não preservou configurar Loop.",
    )?;
    home_idle(a, &state, &model_spy, "Comando legado Loop não inicia")?;
    state.action(a, "loop")?;
    ensure(
        state.session.internet_level() == InternetLevel::Off && !state.session.enabled(),
        "Trocar de modo não pode conceder pesquisa nem autorização local.",
    )?;
    a.set_note("Projeto de exemplo · permissões não concedidas".into());
    frame(a, &mut frames, "01-agente-sem-grant.png", wide)?;
    dock.push(dock_measure(a, wide, true, "agente-vazio-1120")?);
    virtual_size(a, preferred)?;
    dock.push(dock_measure(a, preferred, true, "agente-vazio-1284")?);
    frame(a, &mut frames, "25-dock-agente-vazio-1284.png", preferred)?;
    virtual_size(a, wide)?;
    // The folder lives inside the disposable fixture, and none of its absolute
    // paths are shown. This code does not open the folder picker or activate a tool.
    a.set_sidebar_project_name("Projeto de exemplo".into());
    a.set_sidebar_project_hover_path("".into());
    a.set_project("Projeto de exemplo".into());
    a.set_note("Pasta sintética · Internet desligada · Nenhuma permissão concedida".into());
    for (id, action) in [
        (6, "effort-next"),
        (7, "plan"),
        (8, "loop"),
        (9, "command-project"),
    ] {
        click(a, target(a, id)?, PointerEventButton::Left)?;
        expect_event(&actions, action.to_owned(), "Controles diretos do Agente")?;
    }
    frame(a, &mut frames, "13-agente-controles-diretos.png", wide)?;
    controller_frame(a, &mut frames, wide, 2, 3, "10-ajustes-agente.png")?;
    // Only the visual mode is projected to display the conditional setting.
    // The controller and web ledger remain Off; no request or grant is delivered.
    a.set_internet_level(2);
    a.set_note("Web simulada · Nenhuma consulta ou permissão".into());
    controller_frame(
        a,
        &mut frames,
        wide,
        2,
        3,
        "14-agente-revisao-condicional.png",
    )?;
    a.set_internet_level(0);
    a.set_note("Pasta sintética · Internet desligada · Nenhuma permissão concedida".into());
    controller_frame(
        a,
        &mut frames,
        wide,
        0,
        1,
        "11-agente-pasta-e-biblioteca.png",
    )?;
    // Show the conditional fields without starting a loop or applying its options.
    a.set_looping(true);
    a.set_verifier("cargo test --locked".into());
    a.set_cycles("3".into());
    a.set_note("Loop ilustrativo · configuração visível, execução não iniciada".into());
    controller_frame(a, &mut frames, wide, 2, 3, "12-agente-config-loop.png")?;
    a.set_looping(false);
    a.set_verifier("".into());
    a.set_cycles("5".into());

    // Validate the Agente controls again at the native minimum logical width.
    let agent_narrow = (760, 560);
    let resized = LogicalSize::new(agent_narrow.0 as f32, agent_narrow.1 as f32);
    a.window().set_size(resized);
    a.window()
        .dispatch_event(WindowEvent::Resized { size: resized });
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;
    a.set_note("Pasta sintética · Nenhuma permissão concedida".into());
    ensure(a.get_agent(), "O redimensionamento trocou o modo Agente.")?;
    inset_check(a, agent_narrow.0, agent_narrow.1)?;
    dock.push(dock_measure(a, agent_narrow, true, "agente-vazio-760")?);
    frame(
        a,
        &mut frames,
        "15-agente-estreito-controles.png",
        agent_narrow,
    )?;
    for (id, action) in [
        (6, "effort-next"),
        (7, "plan"),
        (8, "loop"),
        (9, "command-project"),
    ] {
        click(a, target(a, id)?, PointerEventButton::Left)?;
        expect_event(&actions, action.to_owned(), "Controles do Agente a 760 px")?;
    }
    controller_frame(
        a,
        &mut frames,
        agent_narrow,
        2,
        3,
        "16-agente-estreito-ajustes.png",
    )?;
    let resized = LogicalSize::new(wide.0 as f32, wide.1 as f32);
    a.window().set_size(resized);
    a.window()
        .dispatch_event(WindowEvent::Resized { size: resized });
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;
    ensure(
        state.session.internet_level() == InternetLevel::Off
            && !state.session.enabled()
            && state.worker.is_none()
            && !a.get_working(),
        "Capturar opções do Agente não pode autorizar nada nem iniciar um turno.",
    )?;
    state.action(a, "chat-mode")?;
    a.set_online(true);

    state.action(a, "internet-auto")?;
    ensure(
        state.session.internet_level() == InternetLevel::Off,
        "Auto não pode autorizar a rede.",
    )?;
    a.set_draft(QUERY.into());
    a.invoke_qa_focus_prompt();
    key(a, Key::Return);
    expect_event(&actions, "send".to_owned(), "Enter no compositor")?;

    // The real planner and review reducer are used; deliberately never deliver send or accept.
    let plan = auto_policy::suggest(QUERY).ok_or("Plano seguro de demonstração ausente.")?;
    let query = plan
        .public_queries()
        .and_then(|q| q.first().cloned())
        .ok_or("Consulta simulada não autorizável.")?;
    let preview = plan.preview(InternetLevel::Fast);
    state.present_review(
        a,
        Review::Research(Box::new(ResearchChoice {
            agent: false,
            replacing: false,
            project: state.folder.clone(),
            prompt: QUERY.into(),
            plan,
            level: InternetLevel::Fast,
        })),
        preview,
    );
    ensure(
        a.get_research_review()
            && a.get_review().contains(query.as_str())
            && state.worker.is_none()
            && state.session.internet_level() == InternetLevel::Off
            && state.session.web.panel_rows().is_empty(),
        "Revisão anterior ao acesso sem isolamento.",
    )?;
    frame(a, &mut frames, "02-revisao-de-pesquisa.png", wide)?;
    state.action(a, "reject")?;
    ensure(
        !a.get_research_review()
            && state.worker.is_none()
            && state.session.web.panel_rows().is_empty(),
        "Recusa iniciou atividade.",
    )?;

    state.history = vec![PROMPT.into(), ANSWER.into()];
    state.timestamps = vec![None, None];
    state.sources = vec![vec![source()]];
    state.display(a, None);
    let first = a
        .get_turns()
        .row_data(1)
        .ok_or("Turno de resposta não gerado pela projeção real.")?;
    ensure(
        first
            .sources
            .row_data(0)
            .is_some_and(|s| s.title == "Ministério da Cultura"),
        "Fonte da projeção real ausente.",
    )?;
    a.set_draft("".into());
    a.set_note(LABEL.into());
    put_cards(a, cards(&media, false))?;
    frame(a, &mut frames, "03-cartoes-preview-largo.png", wide)?;
    // Create the repeated items on the first paint, then invalidate their live geometry.
    a.set_qa_s18_center_revision(11);
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;

    let link_point = card_hits
        .borrow()
        .get(&(1, 0))
        .copied()
        .ok_or("Alvo do card de fonte não medido.")?;
    click(a, link_point, PointerEventButton::Left)?;
    expect_event(&sources, (1, 0), "Abertura da fonte do card")?;
    ensure(
        state.sources[0][0].url == PUBLIC,
        "A ação não preservou a URL verificada da fixture.",
    )?;
    let inert_point = card_hits
        .borrow()
        .get(&(1, 1))
        .copied()
        .ok_or("Alvo do card sem URL não medido.")?;
    click(a, inert_point, PointerEventButton::Left)?;
    ensure(
        matches!(sources.try_recv(), Err(TryRecvError::Empty)),
        "Card sem URL ficou acionável.",
    )?;

    let narrow = (760, 560);
    a.window()
        .set_size(LogicalSize::new(narrow.0 as f32, narrow.1 as f32));
    put_cards(a, cards(&media, true))?;
    inset_check(a, narrow.0, narrow.1)?;
    frame(a, &mut frames, "04-cartoes-sem-foto-estreito.png", narrow)?;
    a.set_qa_s18_center_revision(12);
    slint::platform::update_timers_and_animations();
    let _ = a.window().take_snapshot()?;
    let seen = measured.borrow();
    ensure(
        seen.get(&(1, 0)) == Some(&(false, true))
            && seen.get(&(1, 1)).is_some_and(|(_, linked)| !*linked),
        "Fallback sem foto perdeu fonte, ou card sem URL ganhou link.",
    )?;
    drop(seen);

    // Record only synthesized panel events after network has already been ruled out.
    let plan = auto_policy::suggest(QUERY).ok_or("Plano sintético indisponível.")?;
    let turn = web::Turn::new(root.clone());
    turn.activate(plan, InternetLevel::Fast)?;
    turn.panel_sent(Some(&query), "Provedor simulado");
    turn.panel_fixture_open(&source());
    turn.lock_research_network();
    turn.end_autonomous();
    turn.panel_finished(Some(&format!("Fonte ilustrativa: {PUBLIC}")));
    state.session.web = turn;
    let _ = paint(a)?;
    click(a, target(a, 5)?, PointerEventButton::Left)?;
    expect_event(
        &actions,
        "research-panel-toggle".to_owned(),
        "Abrir painel compacto pelo cabeçalho",
    )?;
    state.action(a, "research-panel-toggle")?;
    ensure(
        a.get_research_panel_open() && a.get_research_panel_compact(),
        "Pesquisa não abre em modo compacto.",
    )?;
    inset_check(a, narrow.0, narrow.1)?;
    frame(a, &mut frames, "05-pesquisa-compacta.png", narrow)?;
    ensure(
        a.get_qa_research_modal_open()
            && a.get_qa_research_focus_inside()
            && a.get_qa_research_focus_item() == -1,
        "Painel compacto não transferiu foco real inicialmente a Recolher.",
    )?;
    let mut seen_focus = std::collections::BTreeSet::new();
    for backwards in [false, true] {
        for _ in 0..9 {
            let shift: SharedString = char::from(Key::Shift).to_string().into();
            if backwards {
                a.window().dispatch_event(WindowEvent::KeyPressed {
                    text: shift.clone(),
                });
            }
            key(a, Key::Tab);
            if backwards {
                a.window()
                    .dispatch_event(WindowEvent::KeyReleased { text: shift });
            }
            let _ = paint(a)?;
            ensure(
                a.get_qa_research_focus_inside() && a.get_qa_research_modal_open(),
                "Tab/Shift+Tab escapou do painel compacto.",
            )?;
            seen_focus.insert(a.get_qa_research_focus_item());
        }
    }
    ensure(
        seen_focus.contains(&-1)
            && seen_focus.iter().any(|&id| id >= 0)
            && matches!(panel_sources.try_recv(), Err(TryRecvError::Empty)),
        "Navegação não percorreu Recolher e fontes, ou abriu um link.",
    )?;
    key(a, Key::Escape);
    expect_event(
        &actions,
        "research-panel-close".to_owned(),
        "Escape dentro do painel compacto",
    )?;
    state.action(a, "research-panel-close")?;
    ensure(
        !a.get_research_panel_open()
            && !a.get_qa_research_modal_open()
            && a.get_qa_research_toggle_focused(),
        "Escape não recolheu o painel compacto.",
    )?;
    let _ = paint(a)?;
    key(a, Key::Return);
    expect_event(
        &actions,
        "research-panel-toggle".to_owned(),
        "Foco voltou ao botão Pesquisa",
    )?;
    state.action(a, "research-panel-toggle")?;
    let _ = paint(a)?;
    key(a, Key::Escape);
    expect_event(
        &actions,
        "research-panel-close".to_owned(),
        "Segundo fechamento pelo teclado",
    )?;
    state.action(a, "research-panel-close")?;
    ensure(
        !a.get_research_panel_open()
            && !a.get_qa_research_modal_open()
            && a.get_qa_research_toggle_focused(),
        "Painel compacto não permaneceu recolhido.",
    )?;

    let desktop_width = (1480, 800);
    virtual_size(a, desktop_width)?;
    click(a, target(a, 5)?, PointerEventButton::Left)?;
    expect_event(
        &actions,
        "research-panel-toggle".to_owned(),
        "Abrir painel amplo",
    )?;
    state.action(a, "research-panel-toggle")?;
    let _ = paint(a)?;
    ensure(
        a.get_research_panel_open()
            && !a.get_research_panel_compact()
            && !a.get_qa_research_modal_open(),
        "Painel amplo virou modal ou não abriu junto à conversa.",
    )?;
    let editor: Vec<f32> = a.invoke_qa_vision_layout_boxes().iter().collect();
    let point = (
        *editor.get(18).ok_or("X do editor ausente")? + 24.,
        *editor.get(4).ok_or("Y do editor ausente")? + 13.,
    );
    let after_open = (
        a.get_qa_prompt_focused(),
        a.get_qa_research_focus_inside(),
        a.get_qa_research_focus_item(),
    );
    click(a, point, PointerEventButton::Left)?;
    let _ = paint(a)?;
    let after_click = (
        a.get_qa_prompt_focused(),
        a.get_qa_research_focus_inside(),
        a.get_qa_research_focus_item(),
    );
    let original = a.get_draft().to_string();
    type_virtual(a, "x");
    let _ = paint(a)?;
    let typed_ok = a.get_draft().len() == original.len() + 1 && a.get_draft().contains('x');
    eprintln!(
        "QA painel amplo: após abrir {after_open:?}; clique real {point:?}: {after_click:?}; digitou={typed_ok}"
    );
    ensure(
        after_click.0
            && !after_click.1
            && typed_ok
            && matches!(actions.try_recv(), Err(TryRecvError::Empty)),
        &format!(
            "Painel amplo bloqueou o compositor. Clique {point:?}; (editor,painel,item)={after_click:?}; digitou={typed_ok}."
        ),
    )?;
    a.set_draft(original.into());
    key(a, Key::Tab);
    let _ = paint(a)?;
    ensure(
        a.get_research_panel_open()
            && !a.get_qa_research_focus_inside()
            && matches!(actions.try_recv(), Err(TryRecvError::Empty)),
        "Tab no compositor amplo ativou ou ficou preso no painel.",
    )?;
    state.action(a, "research-panel-close")?;
    virtual_size(a, narrow)?;
    state.action(a, "internet-off")?;
    ensure(
        state.session.internet_level() == InternetLevel::Off && !state.session.web.is_autonomous(),
        "Desligar web conservou uma autorização.",
    )?;

    a.set_draft("".into());
    a.set_working(true);
    a.set_busy(true);
    state.prompt = DRAFT.into();
    state.cancel = Default::default();
    state.display(a, Some("…"));
    let initial = state.history.clone();
    state.on(a, Event::Chunk("Trecho sintético temporário.".into()))?;
    ensure(
        a.invoke_qa_prompt_action_matches("Parar".into(), true, false)
            || a.invoke_qa_prompt_action_matches("Parar".into(), true, true),
        "Parar não apareceu no turno ativo.",
    )?;
    click(a, target(a, 3)?, PointerEventButton::Left)?;
    expect_event(&actions, "stop".to_owned(), "Botão Parar")?;
    state.action(a, "stop")?;
    state.on(
        a,
        Event::Chunk("Trecho tardio que não deveria aparecer.".into()),
    )?;
    state.on(
        a,
        Event::Done(Ok("Resposta tardia não deve ser gravada.".into())),
    )?;
    ensure(
        !a.get_working()
            && !a.get_busy()
            && a.get_draft() == DRAFT
            && state.history == initial
            && state.worker.is_none(),
        "Parar alterou a conversa ou não recuperou o rascunho.",
    )?;
    dock.push(dock_measure(a, narrow, false, "chat-com-historico-760")?);
    frame(a, &mut frames, "06-rascunho-recuperado.png", narrow)?;

    model_spy_idle(&model_spy)?;
    fs::write(
        captures.join("chat-preview-proof.json"),
        serde_json::to_vec_pretty(&json!({
            "capture":"interface real Slint via buffer software; dados simulados",
            "frames":frames,"illustrative_asset_count":asset_count,"illustrative_label":LABEL, "dock_geometry":dock, "folder_notice_geometry":notice_geometry, "slash_scroll_changed_pixels":scrolled_pixels, "preferred_size_checked_as_explicit_virtual_buffer_only":[1284,888],
            "window_visible":false,"network_calls":0,"model_calls":0,"model_loopback_connections":0,"private_history":false, "native_picker_opened":false,"picker_result_reducer_tested":true,
            "checks":["tabs","sidebar_hover_and_keyboard","sidebar_single_context_route",
                "composer_dropdowns","enter_dispatch","agent_modes_separate","consent_preview_without_dispatch",
                "exact_fixture_source_callback","unlinked_card_is_inert","no_photo_fallback",
                "compact_research_panel","stop_discards_late_turn_and_recovers_draft","typed_evidence_and_cache_binding","home_composer_docked_empty_and_typing","slash_wheel_and_menu_no_overlap","home_single_library_shortcut","library_inventory_close_keeps_mode_draft_and_grants","folder_blocks_draft_and_image_or_foreign_context_then_resets_grants","compact_panel_tab_trap_escape_and_return_focus","wide_research_panel_is_nonmodal_and_allows_typing","web_off_neutral_760_and_1120","blank_chat_agent_disabled_at_ui_and_reducer","folder_route_and_picker_cancel_accept","folder_notice_explains_scope_after_explicit_selection","folder_notice_centered_wraps_and_replaces_without_affecting_other_notes","settings_keyboard_returns_to_chat_without_access","web_modes_keyboard_no_job_or_grant","loop_config_not_start_and_requires_send","no_loopback_model_connection"],
            "source_links_not_launched":[PUBLIC], "slash_filter":"Chat não sugere /loop; Agente com pasta sugere. Chat digitado manualmente continua bloqueado.",
            "limits":"Sem Basalt real, início/fim de Loop real, seletor Windows, navegador, Narrador, DPI nativo ou interações no desktop."
        }))?,
    )?;
    Ok(())
}

/// Runs in its own process, with no profile, real model or network.
#[test]
#[ignore = "isolated Slint software platform for the integrated Gume title bar"]
fn gume_integrated_chrome_and_composer() -> Result<()> {
    install_platform()?;
    let a = App::new()?;
    a.set_brand_icon(crate::window_chrome::brand_icon()?);
    a.set_online(true);
    a.set_engine_ready(true);
    a.set_active_model("Qwen4-35B-A3B-Unbound-NVFP4".into());
    a.set_sidebar_project_name("painel-workspace".into());
    a.set_busy(false);
    a.set_working(false);
    let (tx, actions) = mpsc::channel();
    a.on_action(move |op| tx.send(op.to_string()).unwrap());
    a.show()?;
    for (w,h) in [(760,560), (800,600), (940,630), (1024,768), (1180,688),
                  (1284,888), (1344,756), (1600,900), (1920,1080)] {
        let size = LogicalSize::new(w as f32, h as f32);
        a.window().set_size(size);
        a.window().dispatch_event(WindowEvent::Resized { size });
        for (agent, web) in [(false,0),(true,0),(false,2),(true,2)] {
            a.set_agent(agent);
            a.set_internet_level(web);
            a.set_effort(if web == 0 { "high" } else { "xhigh" }.into());
            slint::platform::update_timers_and_animations();
            let frame = a.window().take_snapshot()?;
            assert_eq!((frame.width(),frame.height()), (w, h));
            assert!(a.invoke_qa_grid_aligned() && a.get_qa_toolbar_valid(), "{w}x{h} {agent} {web}");
            assert!(a.get_qa_sidebar_picker_fits());
            for row in a.invoke_qa_s18_static_rows().iter() {
                if row.name.starts_with("tab-") { continue; }
                let diff = row.row_top + row.row_height/2. - row.item_top - row.item_height/2.;
                assert!(diff.abs() <= 1., "{} at {w}x{h} offset {diff}", row.name);
            }
        }
    }
    a.set_agent(false);
    let ctrl: SharedString = char::from(Key::Control).to_string().into();
    for blocked in [false, true] {
        a.set_busy(blocked);
        a.window().dispatch_event(WindowEvent::KeyPressed { text: ctrl.clone() });
        a.window().dispatch_event(WindowEvent::KeyPressed { text: "n".into() });
        a.window().dispatch_event(WindowEvent::KeyReleased { text: "n".into() });
        a.window().dispatch_event(WindowEvent::KeyReleased { text: ctrl.clone() });
        assert_eq!(actions.try_recv().ok().as_deref(), if blocked { None } else { Some("new") });
        assert!(actions.try_recv().is_err());
    }
    a.set_busy(false);
    // Hit the centers of the three 42px controls. Verify actions also with a modal open.
    let press = |offset: f32| click(&a, (1920. - offset, 25.), PointerEventButton::Left);
    press(63.)?;
    assert!(a.window().is_maximized());
    press(63.)?;
    assert!(!a.window().is_maximized());
    press(105.)?;
    assert!(a.window().is_minimized());
    a.window().set_minimized(false);
    let (close, requests) = mpsc::channel();
    a.window().on_close_requested(move || {
        close.send(()).unwrap();
        slint::CloseRequestResponse::KeepWindowShown
    });
    a.set_page(11);
    a.window().take_snapshot()?;
    press(21.)?;
    assert!(requests.try_recv().is_ok());
    a.hide()?;
    Ok(())
}
