//! Isolated, synthetic Sprint 18 GUI acceptance fixture (qa feature only).
use super::*;

const PRIVATE: &str = "FIXTURE_PRIVADA_NAO_PROJETAR";
const BODY: &str = "`index.html` está no projeto.\n\n# Resultado\n\n**Revisão** com *ênfase* e `npm run qa`.\n\n- CSS: `css/style.css`\n- Script: `js/app.js`\n- Pasta: `assets/`\n\n```rust\nlet resultado = 41;\n```";
const STEPS: usize = 31;

fn key(a: &App, value: slint::platform::Key) {
    let text: SharedString = char::from(value).to_string().into();
    a.window()
        .dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    a.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn click(a: &App, target: i32) -> Result<()> {
    dispatch_click(a, a.invoke_qa_s18_x(target), a.invoke_qa_s18_y(target))
}

fn open_category(a: &App, target: i32) -> Result<()> {
    click(a, 14)?;
    require(a.get_qa_shell_menu_level()==4,"Ícone do Gume não abriu o menu principal.")?;
    click(a, target)
}

fn check_system_popover(a: &App, events: &Receiver<Event>) -> Result<()> {
    require(!a.get_qa_system_open() && a.get_qa_chat_heading_visible(),
        "A conversa com histórico perdeu seu título ou mostra telemetria fixa.")?;
    click(a,15)?;
    require(a.get_qa_system_open() && a.get_qa_system_fits() && a.invoke_qa_telemetry_fits()
        && a.get_qa_system_compact_enabled() && a.get_qa_system_clear_enabled()
        && (a.get_qa_s18_header_gap()-12.).abs()<=0.51,
        "Popover de telemetria fora da área útil ou ações indisponíveis.")?;
    key(a,slint::platform::Key::Tab);
    require(a.get_qa_system_compact_focused(),"Tab não levou o foco a Compactar.")?;
    key(a,slint::platform::Key::RightArrow);
    require(a.get_qa_system_clear_focused(),"Seta não levou o foco a Limpar.")?;
    key(a,slint::platform::Key::Escape);
    require(!a.get_qa_system_open() && a.get_qa_system_menu_focused(),"Esc não restaurou foco ao ícone de sistema.")?;

    click(a,15)?;click(a,16)?;
    require(!a.get_qa_system_open() && a.get_qa_system_menu_focused(),"Clique fora não dispensou a telemetria.")?;
    key(a,slint::platform::Key::Return);
    require(a.get_qa_system_open(),"Teclado não abriu a telemetria.")?;
    click(a,17)?;
    require(!a.get_qa_system_open() &&
        matches!(events.try_recv(),Ok(Event::Action(command)) if command=="compact"),
        "Compactar não despachou o comando original.")?;
    click(a,15)?; key(a,slint::platform::Key::Tab);
    key(a,slint::platform::Key::RightArrow); enter(a);
    require(!a.get_qa_system_open() &&
        matches!(events.try_recv(),Ok(Event::Action(command)) if command=="clear-conversation"),
        "Limpar pelo teclado não despachou o comando original.")?;
    a.set_busy(true); click(a,15)?;
    require(a.get_qa_system_open() && !a.get_qa_system_compact_enabled() && !a.get_qa_system_clear_enabled(),
        "Ações do sistema foram habilitadas durante uma tarefa.")?;
    key(a,slint::platform::Key::Escape); a.set_busy(false);
    Ok(())
}

// Never dispatch unrelated menu actions or start an engine/tool in the fixture.
fn drain(state: &mut State, a: &App, events: &Receiver<Event>) -> Result<()> {
    while let Ok(event) = events.try_recv() {
        match event {
            Event::RefreshShell => state.on(a, event)?,
            Event::ShellCommand(ref command) if command == "about" || command == "guide" => state.on(a, event)?,
            Event::Action(ref command) if command == "reject" && a.get_page()==13 => state.on(a, event)?,
            _ => return Err("Evento inesperado da interface durante QA isolado.".into()),
        }
    }
    Ok(())
}

fn fixtures(state: &mut State) -> Result<(PathBuf, Vec<u8>, PathBuf)> {
    let project = state.root.join("project");
    for directory in ["assets", "js", "css"] {
        fs::create_dir_all(project.join(directory))?;
    }
    for filename in ["index.html", "css/style.css", "js/app.js"] {
        fs::write(
            project.join(filename),
            b"Fixture inerte, sem conteudo executavel.",
        )?;
    }
    let user = format!("{PRIVATE} • **mensagem literal**");
    let mut trail = Trail::default();
    for (kind, name, status) in [
        (Kind::Read, "index.html", Status::Completed),
        (Kind::List, "assets", Status::Completed),
        (Kind::Verify, "js/app.js", Status::Error),
    ] {
        let id = trail.start(kind, name.into(), Some(name.into()));
        trail.finish(id, status, None);
    }
    trail.close();
    let history_dir = state.root.join("historico");
    fs::create_dir_all(&history_dir)?;
    let path = history_dir.join("qa-s18.json");
    let raw = serde_json::to_vec(&serde_json::json!({
        "messages":[user,BODY],"workspace_dir":project,
        "trails": history::encode_trails(&[trail]),
        "sources": history::encode_sources(&[vec![history::WebSource{
            url:"https://example.com/fixture".into(),title:"Fonte sintética (não abrir)".into(),
            domain:"example.com".into(),authority:"oficial".into(),from_cache:true,fetched_at:None,
        }]]),
        "telemetry":[{"tokens":41,"elapsed_ms":1600,"generation_ms":1000,"estimated":false,"reasoning_ms":null}]
    }))?;
    history::save(&state.root, &path, None, &raw)?;
    let long = history_dir.join("qa-s18-longa.json");
    let mut long_trails = Vec::new();
    let mut messages = Vec::new();
    for n in 1..=100 {
        let mut row = Trail::default();
        let id = row.start(Kind::Read, format!("Leitura local {n}"), None);
        row.finish(id, Status::Completed, None);
        row.close();
        long_trails.push(row);
        messages.extend([
            format!("Pergunta sintética {n}: revisão de texto."),
            format!(
                "Resposta {n}. **Amostra local**. {}",
                "Leitura de dados sintéticos. ".repeat(5)
            ),
        ]);
    }
    history::save(
        &state.root,
        &long,
        None,
        &serde_json::to_vec(&serde_json::json!({
            "messages":messages,"workspace_dir":project,"trails":history::encode_trails(&long_trails)
        }))?,
    )?;
    Ok((path, raw, long))
}

fn equal_link_targets(state: &mut State, a: &App) -> Result<()> {
    let project = state.root.join("project");
    let path = project.join("index.html");
    let absolute = path.to_str().ok_or("Nome da fixture não é UTF-8.")?;
    let absolute = absolute.strip_prefix(r"\\?\").unwrap_or(absolute);
    let comparison = format!("`index.html` e `{absolute}`; fonte no projeto.\n\n`assets/`.");
    let (_hist, _original) = history_fixture(state, a, Some(&project), &comparison)?;
    let turn = message(a)?;
    for printed in ["index.html", absolute, "assets/"] {
        require(
            turn.blocks.iter().filter(|b| !b.code).any(|b| {
                b.runs
                    .iter()
                    .any(|r| r.link_id > 0 && r.text.trim_matches('`') == printed)
            }),
            "A comparação de caminhos não trouxe todos os links clicáveis.",
        )?;
    }
    let scope = crate::local_paths::Scope {
        conversation: Some(&project),
        task: None,
    };
    let relative = crate::local_paths::resolve("index.html", scope)?;
    let full = crate::local_paths::resolve(absolute, scope)?;
    let dir = crate::local_paths::resolve("assets/", scope)?;
    require(
        crate::explorer::RevealToken::from_resolved(&relative)
            == crate::explorer::RevealToken::from_resolved(&full)
            && full.kind == crate::local_paths::Kind::File
            && dir.kind == crate::local_paths::Kind::Directory,
        "Resolver: arquivo relativo e absoluto divergem ou pasta virou arquivo.",
    )
}

#[cfg(windows)]
mod native_frame_trace {
    use std::{cell::RefCell, fs::File, io::Write, time::{SystemTime, UNIX_EPOCH}};
    use windows_sys::Win32::{Foundation::{HWND, LPARAM, LRESULT, WPARAM}, UI::{
        Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass},
        WindowsAndMessaging::{WM_ACTIVATE, WM_CAPTURECHANGED, WM_LBUTTONDOWN, WM_LBUTTONUP,
            WM_NCDESTROY, WM_NCLBUTTONDBLCLK, WM_NCLBUTTONDOWN, WM_NCLBUTTONUP, WM_NCMOUSEMOVE,
            WM_SIZE, WM_SYSCOMMAND},
    }};

    // This module is reached only in the isolated --sprint18-window fixture.
    // Never modify hit tests, command handling, focus, or message return values.
    const ID: usize = 0x1808;
    thread_local! {
        static LOG: RefCell<Option<File>> = const { RefCell::new(None) };
    }

    unsafe extern "system" fn trace(
        hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM, id: usize, _data: usize,
    ) -> LRESULT {
        let name = match message {
            WM_ACTIVATE => Some(("WM_ACTIVATE", wp & 0xffff, false)),
            WM_CAPTURECHANGED => Some(("WM_CAPTURECHANGED", 0, false)),
            WM_LBUTTONDOWN => Some(("WM_LBUTTONDOWN", 0, true)),
            WM_LBUTTONUP => Some(("WM_LBUTTONUP", 0, true)),
            WM_NCLBUTTONDOWN => Some(("WM_NCLBUTTONDOWN", wp, true)),
            WM_NCLBUTTONUP => Some(("WM_NCLBUTTONUP", wp, true)),
            WM_NCLBUTTONDBLCLK => Some(("WM_NCLBUTTONDBLCLK", wp, true)),
            WM_NCMOUSEMOVE if matches!(wp, 8 | 9 | 20) => Some(("WM_NCMOUSEMOVE", wp, true)),
            WM_SYSCOMMAND => Some(("WM_SYSCOMMAND", wp & 0xfff0, false)),
            WM_SIZE => Some(("WM_SIZE", wp, true)),
            WM_NCDESTROY => Some(("WM_NCDESTROY", 0, false)),
            _ => None,
        };
        if let Some((name, value, with_pos)) = name {
            let _ = LOG.try_with(|cell| {
                if let Ok(mut slot) = cell.try_borrow_mut() && let Some(log) = slot.as_mut() {
                    let time = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis();
                    let (x,y) = if with_pos { ((lp as u16) as i16, ((lp >> 16) as u16) as i16) } else { (0,0) };
                    let _ = writeln!(log, r#"{{"unix_ms":{time},"event":"{name}","value":{value},"x":{x},"y":{y}}}"#);
                    let _ = log.flush();
                }
            });
        }
        if message == WM_NCDESTROY {
            // SAFETY: this is our callback and identifier on the window being destroyed.
            unsafe { RemoveWindowSubclass(hwnd, Some(trace), id) };
        }
        // SAFETY: forward the original message unmodified to the existing native chain.
        unsafe { DefSubclassProc(hwnd, message, wp, lp) }
    }

    pub(super) fn attach(hwnd: i64) -> std::io::Result<()> {
        let file = File::create_new("s18-native.jsonl")?;
        LOG.with(|cell| cell.replace(Some(file)));
        // SAFETY: the fixture's own HWND, queried on its UI thread immediately before this call.
        if unsafe { SetWindowSubclass(hwnd as HWND, Some(trace), ID, 0) } == 0 {
            return Err(std::io::Error::other("Cannot install passive fixture trace"));
        }
        Ok(())
    }
}

pub(super) fn window(a: &App) -> Result<()> {
    use slint::winit_030::{EventResult, WinitWindowAccessor, winit::event::WindowEvent as Native};
    use std::{fs::OpenOptions, io::Write, time::{SystemTime, UNIX_EPOCH}};
    // Only executed in the isolated feature=qa --sprint18-window fixture.
    // No message contents, key presses or other process data are logged.
    let log = Rc::new(RefCell::new(OpenOptions::new().write(true).create_new(true)
        .open("s18-lifecycle.jsonl")?));
    let mark = move |event: &str| {
        let line = serde_json::json!({"pid":std::process::id(),
            "unix_ms":SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_millis(),
            "event":event});
        let mut file = log.borrow_mut();
        let _ = writeln!(file,"{line}");
        let _ = file.flush();
    };
    mark("fixture-enter");
    let native_mark = mark.clone();
    a.window().on_winit_window_event(move |_,ev| {
        match ev {
            Native::CloseRequested => native_mark("winit-close-requested"),
            Native::Destroyed => native_mark("winit-destroyed"),
            Native::Resized(s) => native_mark(&format!("resize:{}x{}",s.width,s.height)),
            _ => (),
        }
        EventResult::Propagate
    });
    let close_mark = mark.clone();
    a.window().on_close_requested(move || {
        close_mark("slint-close-requested");
        slint::CloseRequestResponse::HideWindow // default Slint behavior
    });
    a.show()?;
    // Process.MainWindowHandle can refer to a transient top-level helper while
    // winit enters its event loop. Publish the actual Slint window, atomically.
    let weak = a.as_weak();
    let ready_mark = mark.clone();
    slint::Timer::single_shot(Duration::from_millis(120), move || {
        use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        let hwnd = weak.upgrade().and_then(|app| app.window().with_winit_window(|w| {
            match w.window_handle().ok()?.as_raw() {
                RawWindowHandle::Win32(h) => Some(h.hwnd.get() as i64),
                _ => None,
            }
        })).flatten();
        if let Some(hwnd) = hwnd {
            let ready = serde_json::json!({"type":"s18-frame-trace-v2","pid":std::process::id(),"hwnd":hwnd});
            #[cfg(windows)]
            if native_frame_trace::attach(hwnd).is_err() {
                ready_mark("native-trace-failed");
                let _ = slint::quit_event_loop();
                return;
            }
            if fs::write("s18-window.ready.tmp", ready.to_string()).and_then(|()|
                fs::rename("s18-window.ready.tmp","s18-window.ready")).is_ok() {
                ready_mark("window-ready"); return;
            }
        }
        ready_mark("ready-failed");
        let _ = slint::quit_event_loop();
    });
    let timeout_mark = mark.clone();
    slint::Timer::single_shot(Duration::from_secs(90), move || {
        timeout_mark("watchdog-90s");
        let _ = slint::quit_event_loop();
    });
    mark("enter-run");
    let result = a.run();
    mark(if result.is_ok() {"run-return-ok"} else {"run-return-error"});
    result?;
    Ok(())
}

// Measurements come from the actual Slint items after layout, including the
// glyph box, not from calculating where the template says an item should be.
// None uses the current monitor, just like the main fullscreen QA matrix.
const HOME_WIDTHS: [Option<u32>; 12] = [
    Some(760), Some(939), Some(940), Some(1050), Some(1068), Some(1070), Some(1072),
    Some(1098), Some(1179), Some(1180), Some(1280), None,
];
type HomeBoxes = [Option<([f32; 4], bool)>; 4]; // x, y, width, height; label fits

fn check_home_boxes(a: &App, cells: HomeBoxes, window: u32) -> Result<serde_json::Value> {
    let [Some((library, label_fits)), None, None, None] = cells else {
        return Err(format!("Esperava somente o atalho Biblioteca em {window}px: {cells:?}").into());
    };
    let bounds = center_box(a, 0)?;
    let prompt = center_box(a, 1)?;
    let title = center_box(a, 2)?;
    let pills = center_box(a, 3)?;
    let near = |a: f32, b: f32| (a - b).abs() <= 0.75;
    require(a.get_qa_home_screen() && a.get_qa_composer_docked()
        && a.invoke_qa_grid_aligned() && a.invoke_qa_composer_fits(),
        "A tela inicial não tinha eixo, rodapé ou controles íntegros.")?;
    require(title[3] > 0. && pills[3] > 0. && title[1] + title[3] <= library[1] + 0.75
        && pills[1] + pills[3] <= prompt[1] + 0.75 && prompt[2] <= 780.5
        && near(library[0] + library[2]/2., prompt[0] + prompt[2]/2.),
        "Saudação/Biblioteca perderam o eixo ou cruzaram a caixa no rodapé.")?;
    require(label_fits && library.into_iter().all(f32::is_finite)
        && library[0] >= prompt[0] && library[0]+library[2] <= prompt[0]+prompt[2]
        && (24. ..=32.).contains(&library[3]),
        "Biblioteca cortada ou fora do eixo do compositor.")?;
    Ok(serde_json::json!({"width":window,"docked":true,"composer":prompt,
        "work_area":bounds,"greeting":title,"quick_actions":pills,"cells":cells}))
}

fn row_measure(row: &RowMeasure) -> Result<serde_json::Value> {
    let [rt, rh, it, ih] = [row.row_top, row.row_height, row.item_top, row.item_height];
    let error = it + ih / 2. - rt - rh / 2.;
    if !(error.abs() <= 0.51 && ih > 0. && rh >= ih) {
        return Err(format!(
            "Vertical center mismatch {}: row {rt}+{rh}, item {it}+{ih}, delta {error}",
            row.name
        ).into());
    }
    Ok(serde_json::json!({
        "name": row.name.as_str(), "row_y":rt, "row_h":rh, "item_y":it, "item_h":ih, "delta":error
    }))
}

fn measure_named(rows: &[RowMeasure], name: &str, expect: usize) -> Result<Vec<serde_json::Value>> {
    let matches:Vec<_> = rows.iter().filter(|r| r.name.as_str() == name).collect();
    if matches.len() != expect {
        return Err(format!("Expected {expect} live measurements for {name}, got {}",matches.len()).into());
    }
    matches.into_iter().map(row_measure).collect()
}

fn about_layout(a: &App) -> Result<serde_json::Value> {
    let size = a.window().size().to_logical(a.window().scale_factor());
    let boxes: Vec<[f32;4]> = (0..5).map(|i| {
        a.invoke_qa_s18_about_box(i).iter().collect::<Vec<_>>().try_into()
            .map_err(|_| "Missing About layout box".to_owned().into())
    }).collect::<Result<_>>()?;
    let card=boxes[0]; let button=boxes[4]; let near=|x:f32,y:f32| (x-y).abs() <= 0.51;
    require(a.get_qa_s18_about_open() && card[2] <= 360. && card[3] <= 200.
        && near(card[0]+card[2]/2.,size.width/2.) && near(card[1]+card[3]/2.,size.height/2.)
        && near(button[2],100.) && near(button[3],32.),
        "About card/button is not compact or the card is not centered.")?;
    for child in &boxes[1..] {
        require(near(child[0]+child[2]/2.,card[0]+card[2]/2.),
            "About elements do not share the card center axis.")?;
    }
    for adjacent in boxes[1..].windows(2) {
        require(near(adjacent[1][1]-adjacent[0][1]-adjacent[0][3],7.),
            "About elements have uneven vertical gaps.")?;
    }
    require(near(boxes[1][1]-card[1],18.) && near(card[1]+card[3]-button[1]-button[3],18.),
        "About stack has asymmetric padding.")?;
    Ok(serde_json::json!({"card":card,"logo":boxes[1],"title":boxes[2],"description":boxes[3],"close":button}))
}

fn run_shell_window(
    a: &App, mut state: State, events: Receiver<Event>, saved: PathBuf, long: PathBuf,
) -> Result<()> {
    let weak=a.as_weak();
    let failed=Rc::new(RefCell::new(None::<String>));
    let failure=failed.clone();
    let timer=slint::Timer::default();
    a.window().set_size(slint::LogicalSize::new(1070.,740.));
    timer.start(slint::TimerMode::SingleShot,Duration::from_millis(480),move || {
        let Some(a)=weak.upgrade() else {return};
        let checked=(|| -> Result<()> {
            require(!a.window().is_fullscreen(),"Smoke de cabeçalho entrou em fullscreen.")?;
            state.change(&a,None)?; drain(&mut state,&a,&events)?;
            require(!a.get_qa_chat_heading_visible() && !a.get_qa_system_open(),
                "Tela vazia exibe título ou telemetria fixa.")?;
            click(&a,15)?;
            require(a.get_qa_system_open() && a.get_qa_system_fits() &&
                !a.get_qa_system_compact_enabled() && a.get_qa_system_clear_enabled(),
                "Popover vazio fora da área útil ou ações em estados incorretos.")?;
            key(&a,slint::platform::Key::Escape);
            state.change(&a,Some(saved.clone()))?;
            drain(&mut state,&a,&events)?;
            check_system_popover(&a,&events)?;
            click(&a,15)?; snapshot_size(&a,"s18-shell-telemetria.png")?;
            key(&a,slint::platform::Key::Escape);

            open_category(&a,3)?;
            require(a.get_qa_shell_menu_level()==0,"Menu compacto não abriu Arquivo.")?;
            key(&a,slint::platform::Key::LeftArrow);
            require(a.get_qa_shell_menu_level()==4,"Menu não retornou às categorias.")?;
            key(&a,slint::platform::Key::RightArrow);
            require(a.get_qa_shell_menu_level()==0,"Menu não entrou via seta direita.")?;
            click(&a,16)?;
            require(!a.get_qa_s18_menu_open() && a.get_qa_app_menu_focused(),"Clique fora não dispensou o menu.")?;
            click(&a,2)?; drain(&mut state,&a,&events)?;
            open_category(&a,7)?;
            require(a.get_qa_s18_menu_selection()==2 && a.get_qa_s18_menu_cursor()==2,
                &format!("Exibir: nível={}, aba={}, seleção={}, cursor={}.",a.get_qa_shell_menu_level(),a.get_conversation_view(),a.get_qa_s18_menu_selection(),a.get_qa_s18_menu_cursor()))?;
            a.window().dispatch_event(WindowEvent::PointerMoved{
                position:slint::LogicalPosition::new(a.invoke_qa_s18_x(11),a.invoke_qa_s18_y(11)),
            });
            require(a.get_qa_s18_menu_selection()==2 && a.get_qa_s18_menu_cursor()==0,
                &format!("Hover em Chat retornou cursor={} e seleção={}, esperados 0 e 2.",
                    a.get_qa_s18_menu_cursor(),a.get_qa_s18_menu_selection()))?;
            snapshot_size(&a,"s18-shell-exibir.png")?;
            key(&a,slint::platform::Key::Escape);
            require(a.get_conversation_view()==2 && a.get_qa_app_menu_focused(),
                "Escape alterou a aba ou não restaurou foco.")?;
            state.change(&a,Some(long.clone()))?;
            drain(&mut state,&a,&events)?;
            let original=state.history.clone();
            require(original.len()==200,"Fixture de compactação incompleta.")?;
            click(&a,15)?; click(&a,17)?;
            let next_command = |state: &mut State| -> Result<Event> {
                loop {
                    let event=events.try_recv()?;
                    if matches!(event,Event::RefreshShell) {state.on(&a,event)?;} else {return Ok(event);}
                }
            };
            let compact=next_command(&mut state)?;
            require(matches!(&compact,Event::Action(c) if c=="compact"),"Comando Compactar incorreto.")?;
            state.on(&a,compact)?;
            require(state.compact_pairs>0 && state.history==original && a.get_note().contains("Mensagens originais preservadas"),
                "Compactar perdeu o histórico ou não confirmou sua preservação.")?;
            let preserved=fs::read(&long)?;
            click(&a,15)?;key(&a,slint::platform::Key::Tab);key(&a,slint::platform::Key::RightArrow);enter(&a);
            let clear=next_command(&mut state)?;
            require(matches!(&clear,Event::Action(c) if c=="clear-conversation"),"Comando Limpar incorreto.")?;
            state.on(&a,clear)?;
            require(state.history.is_empty() && a.get_qa_home_screen() && a.get_qa_composer_docked()
                && fs::read(&long)?==preserved,
                "Limpar não retornou ao chat vazio ou alterou a conversa salva.")?;
            fs::write("s18-shell-window.ok","Menu compacto e popover nativos passaram sem fullscreen.")?;
            Ok(())
        })();
        if let Err(err)=checked {
            let error=err.to_string();
            let _=fs::write("s17-failure.log",&error);
            *failure.borrow_mut()=Some(error);
        }
        let _=slint::quit_event_loop();
    });
    a.run()?;
    if let Some(error)=failed.borrow_mut().take() {return Err(error.into());}
    require(Path::new("s18-shell-window.ok").is_file(),"Smoke de cabeçalho não concluiu.")
}

pub(super) fn run(a: &App, mut state: State) -> Result<()> {
    let (tx, events) = mpsc::channel();
    state.tx = tx.clone();
    app_shell::connect(a, &tx);
    app_activity::connect(a, &tx);
    let actions=tx.clone();
    a.on_action(move |action| { let _=actions.send(Event::Action(action.into())); });
    fs::write(state.root.join("painel/Guia-Bobo-AI.md"),
        "Guia sintético; não usa motor local.\n".repeat(80))?;
    let cfg = engine::config(&state.root);
    require(!cfg.exists(), "A fixture não pode ter motor configurado.")?;
    let (saved, raw, long) = fixtures(&mut state)?;
    equal_link_targets(&mut state, a)?;
    if std::env::args().any(|arg| arg=="--s18-shell-window") {
        return run_shell_window(a,state,events,saved,long);
    }
    let weak = a.as_weak();
    let failure = Rc::new(RefCell::new(None::<String>));
    let failed = failure.clone();
    let boxes = Rc::new(RefCell::new([None; 4]));
    let observed = boxes.clone();
    a.on_qa_s18_home_cell(move |i, x, y, w, h, label_fits| {
        if let Some(slot) = observed.borrow_mut().get_mut(i as usize) {
            *slot = Some(([x, y, w, h], label_fits));
        }
    });
    let rows = Rc::new(RefCell::new(Vec::<RowMeasure>::new()));
    let observed_rows = rows.clone();
    a.on_qa_s18_row(move |row| { observed_rows.borrow_mut().push(row); });

    let mut report = serde_json::json!({"modes":{}, "performance":{}});
    let mut tick: usize = 0;
    let mut visited = Instant::now();
    let mut wide_sidebar = 0f32;
    let timer = slint::Timer::default();
    timer.start(slint::TimerMode::Repeated,Duration::from_millis(310),move || {
        let Some(a)=weak.upgrade() else {return};
        let sample=tick;
        let step=sample.saturating_sub(3*HOME_WIDTHS.len());
        tick+=1;
        let sample_rows = || {
            rows.borrow_mut().clear();
            a.set_qa_s18_center_revision(a.get_qa_s18_center_revision()+1);
        };
        let checked=(|| -> Result<()> {
            // Slint can deliver property-changed callbacks on the next loop turn.
            drain(&mut state,&a,&events)?;
            if let Some(&desired) = HOME_WIDTHS.get(sample / 3) {
                let h = if desired == Some(760) {575} else {740};
                match sample % 3 {
                    0 => {
                        if sample == 0 { state.change(&a,None)?; a.set_note("".into()); }
                        if let Some(w) = desired { a.window().set_size(slint::LogicalSize::new(w as f32, h as f32)); }
                        else { a.window().set_fullscreen(true); }
                    }
                    1 => { *boxes.borrow_mut()=[None;4]; a.set_qa_s18_home_revision((sample+1) as i32); sample_rows(); }
                    _ => {
                        let logical = a.window().size().to_logical(a.window().scale_factor());
                        let (w,actual_h) = (logical.width.round() as u32,logical.height.round() as u32);
                        let key = if let Some(target) = desired {
                            require(w == target && actual_h == h, "Home geometry ran at unexpected client size.")?;
                            target.to_string()
                        } else {
                            require(a.window().is_fullscreen(), "Home geometry did not enter native fullscreen.")?;
                            "fullscreen".to_owned()
                        };
                        let mut entry = check_home_boxes(&a,*boxes.borrow(),w)?;
                        let static_rows = a.invoke_qa_s18_static_rows();
                        require(static_rows.row_count() == 11, "Missing permanent shell row measurements.")?;
                        let alignment = static_rows.iter().map(|row| row_measure(&row)).collect::<Result<Vec<_>>>()?;
                        entry["vertical_centers"] = alignment.into();
                        entry["height"] = actual_h.into(); report["home_grid"][key]=entry;
                        if desired == Some(1072) { snapshot_size(&a,"s18-home-1072.png")?; }
                        if desired.is_none() { a.window().set_fullscreen(false); }
                    }
                }
                return Ok(());
            }
            let Some(&mode)=MODES.get(step/STEPS) else {return Err("Matriz visual extrapolada.".into())};
            let capture=|name:&str| snapshot_size(&a,&format!("s18-{mode}-{name}.png"));
            match step%STEPS {
                0 => {
                    match mode {
                        "default"=>a.window().set_size(slint::LogicalSize::new(1070.,740.)),
                        "small"=>a.window().set_size(slint::LogicalSize::new(760.,575.)),
                        "wide"=>a.window().set_size(slint::LogicalSize::new(1280.,800.)),
                        _=>a.window().set_fullscreen(true),
                    }
                    a.set_busy(false); a.set_working(false); state.change(&a,None)?;
                    a.set_note("".into());
                    require(a.get_conversation_view()==0,"Nova conversa não abriu Chat.")?;
                }
                1 => {
                    let (w,h)=capture("home")?;
                    require(mode!="full"||a.window().is_fullscreen(),"Tela cheia nativa ausente.")?;
                    report["modes"][mode]=serde_json::json!({"width":w,"height":h,"native_fullscreen":a.window().is_fullscreen()});
                    report["modes"][mode]["composer_empty"] = serde_json::json!(center_box(&a, 1)?);
                    state.change(&a,Some(saved.clone()))?;
                    a.set_note("".into());
                    // Measure the same source pill after the new Sources disclosure is open.
                    a.invoke_qa_set_source_fixture_open(true);
                    a.invoke_qa_s17_probe();
                }
                2 => {
                    require(message(&a)?.sources.row_count()==1,"A fonte sintética não chegou à resposta.")?;
                    sample_rows();
                }
                3 => {
                    let turn=message(&a)?;
                    require(turn.body.as_bytes()==BODY.as_bytes(),"Texto original mudou ao renderizar.")?;
                    let fenced=turn.blocks.iter().find(|b| b.code).ok_or("Bloco cercado ausente.")?;
                    require(fenced.language=="rust" && fenced.text.contains("let resultado = 41;") && fenced.runs.row_count()==0,"Card cercado perdeu código/linguagem ou ganhou link.")?;
                    for path in ["index.html","style.css","app.js"] {text_token(&a,path)?;}
                    require(turn.blocks.iter().any(|b|!b.code && b.rich!=slint::StyledText::from_plain_text(&b.text)),"Nenhum formato de texto rico visível.")?;
                    require(a.get_qa_s17_composer_bottom()<=a.get_qa_s17_window_height() && a.get_qa_s17_feed_overflow_x()<=1.,"Chat/compositor excederam a área útil.")?;
                    let docked=center_box(&a,1)?;
                    let empty = &report["modes"][mode]["composer_empty"];
                    let empty_bottom = empty[1].as_f64().ok_or("Falta medir tela vazia.")?
                        + empty[3].as_f64().ok_or("Falta altura do compositor vazio.")?;
                    require(!a.get_qa_home_screen() && a.get_qa_composer_docked()
                        && a.invoke_qa_grid_aligned()
                        && (f64::from(docked[1] + docked[3]) - empty_bottom).abs() <= 3.
                        && center_box(&a,3)?[3]==0.,
                        "O histórico existente não acoplou o mesmo compositor ao rodapé.")?;
                    report["modes"][mode]["composer_history"]=serde_json::json!(docked);
                    report["modes"][mode]["vertical_centers"]["sources"]=measure_named(&rows.borrow(),"source-pill",1)?.into();
                    capture("chat")?;
                    check_system_popover(&a,&events)?;
                    click(&a,15)?;
                    capture("telemetria")?;
                    key(&a,slint::platform::Key::Escape);
                    open_category(&a,3)?;
                }
                4 => {
                    require(a.get_qa_shell_menu_level()==0,"Menu compacto não abriu Arquivo.")?;
                    key(&a,slint::platform::Key::LeftArrow);
                    require(a.get_qa_shell_menu_level()==4,"Seta esquerda não voltou ao menu compacto.")?;
                    key(&a,slint::platform::Key::RightArrow);
                    require(a.get_qa_shell_menu_level()==0,"Seta direita não abriu Arquivo.")?;
                    capture("menu")?;
                    key(&a,slint::platform::Key::Escape);
                }
                5 => {
                    require(!a.get_qa_s18_menu_open() && a.get_qa_app_menu_focused(),"Esc não fechou o menu/restaurou foco.")?;
                    enter(&a);click(&a,16)?;
                    require(!a.get_qa_s18_menu_open() && a.get_qa_app_menu_focused(),"Clique fora não dispensou o menu.")?;
                    open_category(&a,7)?;
                    require(a.get_qa_s18_menu_open(),"Exibir não abriu.")?;
                    key(&a,slint::platform::Key::DownArrow);
                    enter(&a);
                    drain(&mut state,&a,&events)?;
                }
                6 => {
                    require(!a.get_qa_s18_menu_open() && a.get_conversation_view()==1,"Menu Exibir: setas/Enter não abriram Trajetória.")?;
                    let count:usize=a.get_trajectory_groups().iter().map(|g|g.rows.row_count()).sum();
                    require(a.get_trajectory_groups().iter().any(|g|g.rows.iter().any(|r|token(&r.runs,"assets").is_ok())),"A atividade de pasta perdeu o link seguro.")?;
                    require(count==3,"A aba não projetou as três ações reais da fixture.")?;
                    require(!a.get_qa_s18_group_open(),"Primeiro grupo deveria começar recolhido.")?;
                    click(&a,4)?;
                }
                7 => { sample_rows(); }
                8 => {
                    require(a.get_qa_s18_group_open(),"Grupo não expandiu por clique no cabeçalho.")?;
                    report["modes"][mode]["vertical_centers"]["activity"]=measure_named(&rows.borrow(),"activity-status",3)?.into();
                    capture("trajectory")?;
                    click(&a,5)?;
                    drain(&mut state,&a,&events)?;
                }
                9 => {
                    let groups=a.get_trajectory_groups();
                    let statuses:Vec<_>=groups.iter().flat_map(|g|g.rows.iter().map(|r|r.status.clone()).collect::<Vec<_>>()).collect();
                    require(a.get_trajectory_filter()==4 && statuses.len()==1 && statuses[0]=="error","Filtro Erros não isolou a única falha.")?;
                    capture("errors")?;
                    click(&a,2)?;
                    drain(&mut state,&a,&events)?;
                }
                10 => {
                    let metrics=a.get_stat_metrics();
                    require(a.get_conversation_view()==2 && metrics.row_count()>0,"Estatísticas vazias ou aba errada.")?;
                    let joined=metrics.iter().map(|m|format!("{} {} {}",m.label,m.value,m.detail)).collect::<Vec<_>>().join(" | ");
                    require(metrics.iter().any(|m|m.label=="Tokens gerados" && m.value=="41") && metrics.iter().any(|m|m.label=="Ações registradas" && m.value=="3") && metrics.iter().any(|m|m.label=="Erros registrados" && m.value=="1") && !joined.contains(PRIVATE) && !joined.contains("resultado =") && !joined.contains("index.html"),"Estatísticas não contêm a medida salva ou expõem conteúdo/local.")?;
                    capture("stats")?;
                    click(&a,0)?;
                    drain(&mut state,&a,&events)?;
                }
                11 => {
                    require(a.get_conversation_view()==0,"Clique na aba Chat falhou.")?;
                    a.set_draft("rascunho de teste não enviado".into());
                    a.set_working(true);a.set_busy(true);
                    state.begin_activity(true,Trail::default());
                    let mut live=Trail::default();
                    live.start(Kind::Read,"index.html".into(),Some("index.html".into()));
                    state.on(&a,Event::Activity(Update::Trail(live)))?;
                    state.tick_activity(&a);
                    click(&a,1)?;
                    drain(&mut state,&a,&events)?;
                }
                12 => {
                    require(a.get_conversation_view()==1 && a.get_working() && a.get_busy() && a.get_live_activity().row_count()==1,"Trocar de aba mexeu na execução ou perdeu atividade.")?;
                    click(&a,2)?;
                    drain(&mut state,&a,&events)?;
                    click(&a,0)?;
                    drain(&mut state,&a,&events)?;
                    a.set_task_phase("Executando tarefa de QA".into());
                    a.set_task_present(true);
                }
                13 => {
                    require(a.get_conversation_view()==0 && a.get_busy() && a.get_working() && a.get_draft()=="rascunho de teste não enviado" && message(&a)?.body.as_bytes()==BODY.as_bytes(),"Alternância de aba alterou o Chat ou perdeu rascunho.")?;
                    capture("working")?;
                    sample_rows();
                }
                14 => {
                    report["modes"][mode]["vertical_centers"]["task"]=measure_named(&rows.borrow(),"task-status",1)?.into();
                    a.set_task_present(false);
                    state.activity_stopped();a.set_busy(false);a.set_working(false);
                    require(fs::read(&saved)?==raw && !cfg.exists(),"Histórico original ou configuração alterados.")?;
                    wide_sidebar=a.get_qa_s18_sidebar_width(); click(&a,6)?;
                }
                15 => {
                    require((a.get_qa_s18_sidebar_width()-wide_sidebar).abs()>50.,"A lateral não mudou de largura.")?;
                    capture("sidebar-alternate")?;
                    click(&a,6)?;
                }
                16 => {
                    require((a.get_qa_s18_sidebar_width()-wide_sidebar).abs()<2.,"O segundo clique não restaurou a largura da lateral.")?;
                    if mode=="full" {
                        visited=Instant::now();
                        state.change(&a,Some(long.clone()))?;
                        report["performance"]["history_open_ms"]=serde_json::json!(visited.elapsed().as_millis() as u64);
                        require(a.get_turns().row_count()==200,"Histórico grande perdeu turnos.")?;
                        visited=Instant::now();
                    }
                }
                17 => {
                    if mode=="full" {
                        report["performance"]["event_loop_after_open_ms"]=serde_json::json!(visited.elapsed().as_millis() as u64);
                        visited=Instant::now();
                        click(&a,2)?; drain(&mut state,&a,&events)?;
                        report["performance"]["stats_dispatch_ms"]=serde_json::json!(visited.elapsed().as_millis() as u64);
                        visited=Instant::now();
                    }
                }
                18 => {
                    if mode=="full" {
                        require(a.get_conversation_view()==2 && a.get_stat_metrics().row_count()>0,"Estatísticas não responderam após 200 mensagens.")?;
                        report["performance"]["event_loop_after_stats_ms"]=serde_json::json!(visited.elapsed().as_millis() as u64);
                        report["performance"]["messages"]=200.into();
                        report["performance"]["scheduled_interval_ms"]=310.into();
                        click(&a,1)?;drain(&mut state,&a,&events)?;
                    }
                }
                19 => {if mode=="full" {require(a.get_conversation_view()==1 && a.get_trajectory_page()==0 && a.get_trajectory_page_count()==5,"Paginação não dividiu 100 rodadas em 5 páginas.")?; click(&a,8)?;drain(&mut state,&a,&events)?;}}
                20 => {if mode=="full" {require(a.get_trajectory_page()==1 && a.get_trajectory_groups().row_count()>0,"Botão da trajetória não acessou rodadas anteriores.")?; click(&a,0)?;drain(&mut state,&a,&events)?;require(a.get_turns().row_count()==200 && a.get_conversation_view()==0,"Chat grande não foi preservado ao voltar.")?;}}
                21 => {
                    click(&a,2)?; drain(&mut state,&a,&events)?; open_category(&a,7)?;
                }
                22 => {
                    require(a.get_conversation_view()==2 && a.get_qa_s18_menu_cursor()==2
                        && a.get_qa_s18_menu_selection()==2,"Exibir não iniciou na aba Estatísticas ativa.")?;
                    capture("exibir-estatisticas")?;
                    a.window().dispatch_event(WindowEvent::PointerMoved{
                        position:slint::LogicalPosition::new(a.invoke_qa_s18_x(11),a.invoke_qa_s18_y(11))
                    });
                }
                23 => {
                    require(a.get_qa_s18_menu_cursor()==0 && a.get_qa_s18_menu_selection()==2
                        && a.get_conversation_view()==2,"Hover em Chat apagou a seleção de Estatísticas.")?;
                    capture("exibir-hover")?;
                    key(&a,slint::platform::Key::Escape);
                    require(!a.get_qa_s18_menu_open() && a.get_conversation_view()==2,"Esc alterou a aba ativa.")?;
                    open_category(&a,7)?; click(&a,11)?; drain(&mut state,&a,&events)?;
                }
                24 => {
                    require(a.get_conversation_view()==0,"Exibir não ativou Chat sob clique.")?;
                    open_category(&a,7)?;
                    require(a.get_qa_s18_menu_cursor()==0 && a.get_qa_s18_menu_selection()==0,"Exibir não refletiu Chat ativo.")?;
                    key(&a,slint::platform::Key::Escape);
                    open_category(&a,10)?; key(&a,slint::platform::Key::UpArrow); enter(&a);
                    drain(&mut state,&a,&events)?;
                }
                25 => {
                    report["modes"][mode]["about_layout"]=about_layout(&a)?;
                    capture("sobre")?;
                    // Close through the rendered button, not by setting a page.
                    click(&a,12)?;
                }
                26 => {
                    require(!a.get_qa_s18_about_open() && a.get_page()==0,"Fechar não dispensou Sobre o Gume.")?;
                    open_category(&a,10)?; key(&a,slint::platform::Key::UpArrow); enter(&a);
                    drain(&mut state,&a,&events)?;
                    require(a.get_qa_s18_about_open(),"Sobre não reabriu antes de testar Escape.")?;
                    key(&a,slint::platform::Key::Escape);
                    require(!a.get_qa_s18_about_open() && a.get_page()==0,"Escape não dispensou Sobre o Gume.")?;
                    a.set_page(11);
                }
                27 => { sample_rows(); }
                28 => {
                    report["modes"][mode]["vertical_centers"]["engine"]=measure_named(&rows.borrow(),"engine-logo",1)?.into();
                    capture("motor")?;
                    a.set_page(0);
                    open_category(&a,10)?; enter(&a); drain(&mut state,&a,&events)?;
                }
                29 => {
                    require(a.get_page()==13 && a.get_qa_history_dialog_title()=="Guia do Gume",
                        "Guia longo deixou de abrir no painel de documentos.")?;
                    a.window().dispatch_event(WindowEvent::PointerScrolled {
                        position:slint::LogicalPosition::new(a.invoke_qa_s18_x(13),a.invoke_qa_s18_y(13)),
                        delta_x:0.,delta_y:-95.,
                    });
                }
                30 => {
                    require(a.get_qa_s18_guide_offset() < -10.,"Guia longo não rolou sob o ponteiro.")?;
                    report["modes"][mode]["guide_offset"]=a.get_qa_s18_guide_offset().into();
                    key(&a,slint::platform::Key::Escape); drain(&mut state,&a,&events)?;
                    require(a.get_page()==0,"Esc não fechou o Guia.")?;
                    for check in ["raw_body","typed_code_card","rich_text","workspace_links","layout","native_menu_keys","click_group","errors_only","stats_privacy","busy_draft","history_unchanged","vertical_centers","view_selection","system_popover","about_layout","guide_scroll"] {
                        report["modes"][mode]["checks"][check]=true.into();
                    }
                    if mode=="full" {
                        fs::write("s18-manifest.json",serde_json::to_vec_pretty(&report)?)?;
                        fs::write("s18-smoke.ok","Matriz de QA Sprint 18 concluída.")?;
                        slint::quit_event_loop()?;
                    }
                }
                _=>unreachable!(),
            }
            Ok(())
        })();
        if let Err(e)=checked {
            *failed.borrow_mut()=Some(format!("S18 passo {step} ({}): {e}",step%STEPS));
            let _=slint::quit_event_loop();
        }
    });
    a.run()?;
    if let Some(e) = failure.borrow_mut().take() {
        return Err(e.into());
    }
    require(
        Path::new("s18-smoke.ok").is_file(),
        "Matriz visual Sprint 18 incompleta.",
    )
}
