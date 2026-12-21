//! Isolated rendering and input-routing checks for the compact sidebar.
use super::*;

const ROWS: usize = 160;
const STEPS: usize = 14;

#[derive(Debug, PartialEq, Eq)]
enum Input {
    Action(String),
    Close,
    Manage(i32),
    Conversation(i32),
    Recent(i32),
}

#[derive(Clone, Copy, Debug)]
struct Row {
    index: i32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    title_x: f32,
    menu_x: f32,
    menu_y: f32,
    fits: bool,
}

fn key(a: &App, key: slint::platform::Key) {
    let text: SharedString = char::from(key).to_string().into();
    a.window().dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
    a.window().dispatch_event(WindowEvent::KeyReleased { text });
}

fn position(a: &App, id: i32) -> Result<(f32, f32)> {
    let fields = a.invoke_qa_sidebar_target(id);
    let (Some(x), Some(y)) = (fields.row_data(0), fields.row_data(1)) else {
        return Err("Alvo da lateral não encontrado.".into());
    };
    Ok((x, y))
}

fn click(a: &App, id: i32) -> Result<()> {
    let (x, y) = position(a, id)?;
    dispatch_click(a, x, y)
}

fn wheel(a: &App, delta_y: f32) -> Result<()> {
    let (x, y) = position(a, 2)?;
    a.window().dispatch_event(WindowEvent::PointerScrolled {
        position: slint::LogicalPosition::new(x, y), delta_x:0., delta_y,
    });
    Ok(())
}

fn expect(events: &Receiver<Input>, expected: Input) -> Result<()> {
    let got = events.try_recv()?;
    if got == expected { Ok(()) } else {
        Err(format!("Evento da lateral: esperado {expected:?}, recebido {got:?}").into())
    }
}

fn checked_row(a: &App, r: Option<Row>, index: i32) -> Result<Row> {
    let r = r.ok_or("A instância de HistoryRow não reportou a geometria.")?;
    if r.index != index || !r.fits || r.title_x >= r.menu_x || r.menu_x >= r.width
        || r.menu_y <= 0. || r.menu_y >= r.height
        || r.y+r.menu_y >= a.get_qa_sidebar_footer_y() {
        return Err(format!("Geometria da conversa inválida: {r:?}").into());
    }
    Ok(r)
}

pub(super) fn run(a: &App) -> Result<()> {
    // Keep all actions local to the QA process. No real folders, exit,
    // backups, engines or configuration are triggered by the fixture.
    let (tx, rx) = mpsc::channel();
    let t=tx.clone(); a.on_action(move |s| { let _=t.send(Input::Action(s.to_string())); });
    let t=tx.clone(); a.on_shell_command(move |s| { if s=="quit" { let _=t.send(Input::Close); } });
    let t=tx.clone(); a.on_manage(move |i| { let _=t.send(Input::Manage(i)); });
    let t=tx.clone(); a.on_open_index(move |i| { let _=t.send(Input::Conversation(i)); });
    a.on_open_recent(move |i| { let _=tx.send(Input::Recent(i)); });

    a.set_titles(ModelRc::new(VecModel::from((0..ROWS).map(|i|
        format!("Conversa histórica {i:03} com título longo em português e descrição de referência").into()
    ).collect::<Vec<SharedString>>())));
    a.set_pins(ModelRc::new(VecModel::from((0..ROWS).map(|i| i<3).collect::<Vec<bool>>())));
    a.set_active(0);
    a.set_sidebar_project_name("Oficina São José".into());
    a.set_sidebar_project_hover_path(r"C:\Fixture\Projetos\Oficina São José".into());
    a.set_recent_projects(ModelRc::new(VecModel::from(vec![
        QuickEntry{label:"Primeiro projeto".into(),detail:"Conversa da fixture".into(),value:"".into()},
        QuickEntry{label:"Segundo projeto".into(),detail:"Segunda conversa".into(),value:"".into()},
    ])));
    a.set_engine_managed(true);
    a.set_loaded(true);
    a.set_online(true);

    let measured=Rc::new(RefCell::new(None::<Row>));
    let recent=measured.clone();
    a.on_qa_sidebar_row_sample(move |index,x,y,width,height,title_x,menu_x,menu_y,fits| {
        *recent.borrow_mut()=Some(Row{index,x,y,width,height,title_x,menu_x,menu_y,fits});
    });
    let failure=Rc::new(RefCell::new(None::<String>));
    let failed=failure.clone();
    let weak=a.as_weak();
    let mut tick=0;
    let mut resize_started=std::time::Instant::now();
    let mut report=serde_json::json!({"history_rows":ROWS,"modes":{}});
    let timer=slint::Timer::default();
    timer.start(slint::TimerMode::Repeated,Duration::from_millis(180),move || {
        let Some(a)=weak.upgrade() else {return};
        let i=tick;
        tick+=1;
        let mode=MODES[i/STEPS];
        let passed=(|| -> Result<()> {
            match i%STEPS {
                0 => {
                    resize_started=std::time::Instant::now();
                    if mode=="full" { a.window().set_fullscreen(true); }
                    else {
                        let (w,h)=match mode {"small"=>(760.,575.),"wide"=>(1280.,800.),_=>(1070.,740.)};
                        a.window().set_size(slint::LogicalSize::new(w,h));
                    }
                }
                1 => { wheel(&a,20000.)?; }
                2 => {
                    let size=a.window().size().to_logical(a.window().scale_factor());
                    let width=match mode {"small"=>760.,"wide"=>1280.,"full"=>size.width,_=>1070.};
                    require((size.width-width).abs()<=1. && (mode!="full" || a.window().is_fullscreen()),
                        "Matriz da lateral foi executada no tamanho errado.")?;
                    require(a.get_qa_sidebar_picker_fits() && (a.get_qa_sidebar_footer_height()-65.).abs()<=0.51,
                        "Rótulo cruzou o chevron ou o rodapé não ficou em duas linhas.")?;
                    require(a.get_qa_sidebar_scroll_y().abs()<0.51,"Não voltou ao início da lista.")?;
                    report["modes"][mode]=serde_json::json!({
                        "width":size.width,"height":size.height,"resize_to_input_ms":resize_started.elapsed().as_millis()
                    });
                    *measured.borrow_mut()=None;
                    a.invoke_qa_sidebar_measure(0);
                }
                3 => {
                    let r=checked_row(&a,*measured.borrow(),0)?;
                    dispatch_click(&a,r.x+r.menu_x,r.y+r.menu_y)?;expect(&rx,Input::Manage(0))?;
                    dispatch_click(&a,r.x+r.title_x,r.y+r.menu_y)?;expect(&rx,Input::Conversation(0))?;
                    key(&a,slint::platform::Key::Tab);key(&a,slint::platform::Key::Return);
                    expect(&rx,Input::Manage(0))?;
                    if mode=="small" {snapshot_size(&a,"s18-sidebar-760.png")?;}
                    wheel(&a,-2350.)?;
                }
                4 => {
                    require(a.get_qa_sidebar_scroll_y() < -2200.,"A roda não percorreu a lista longa.")?;
                    *measured.borrow_mut()=None;a.invoke_qa_sidebar_measure(50);
                }
                5 => {
                    let r=checked_row(&a,*measured.borrow(),50)?;
                    dispatch_click(&a,r.x+r.menu_x,r.y+r.menu_y)?;expect(&rx,Input::Manage(50))?;
                    report["modes"][mode]["scroll_y"]=a.get_qa_sidebar_scroll_y().into();
                }
                6 => {
                    click(&a,0)?;require(a.get_qa_sidebar_popup()==1,"Seletor de projetos não abriu.")?;
                    if mode=="small" {snapshot_size(&a,"s18-sidebar-projetos-760.png")?;}
                    key(&a,slint::platform::Key::Escape);
                    require(a.get_qa_sidebar_popup()==0,"Escape não fechou o seletor.")?;
                    key(&a,slint::platform::Key::Return);
                    require(a.get_qa_sidebar_popup()==1,"Não reabriu via teclado.")?;
                    key(&a,slint::platform::Key::DownArrow);key(&a,slint::platform::Key::DownArrow);
                    require(a.get_qa_sidebar_cursor()==2,"Setas não selecionaram o projeto recente.")?;
                    key(&a,slint::platform::Key::Return);expect(&rx,Input::Recent(1))?;
                }
                7 => {
                    click(&a,0)?;click(&a,5)?;expect(&rx,Input::Recent(0))?;
                    click(&a,0)?;key(&a,slint::platform::Key::Return);expect(&rx,Input::Action("folder".into()))?;
                    click(&a,3)?;expect(&rx,Input::Action("new".into()))?;
                }
                8 => {
                    click(&a,4)?;
                    let text:SharedString="Z".into();
                    a.window().dispatch_event(WindowEvent::KeyPressed {text:text.clone()});
                    a.window().dispatch_event(WindowEvent::KeyReleased {text});
                    require(a.get_filter()=="Z","Filtro da lista não aceitou a digitação.")?;
                    a.set_filter("".into());
                    click(&a,8)?;expect(&rx,Input::Action("backup".into()))?;
                    click(&a,9)?;require(a.get_page()==31,"A engrenagem não abriu Configurações.")?;a.set_page(0);
                    click(&a,10)?;expect(&rx,Input::Close)?;
                }
                9 => {
                    click(&a,1)?;
                    require(a.get_qa_sidebar_popup()==2,"Ferramentas não abriu no rodapé.")?;
                    if mode=="small" {snapshot_size(&a,"s18-sidebar-ferramentas-760.png")?;}
                    for (j,action) in ["engine-settings","logs","settings-hub","free","power"].into_iter().enumerate() {
                        if j!=0 {click(&a,1)?;}
                        for _ in 0..j { key(&a,slint::platform::Key::DownArrow); }
                        key(&a,slint::platform::Key::Return);
                        if action=="settings-hub" { require(a.get_page()==31,"Configurações não abriu pelo menu.")?;a.set_page(0); } else { expect(&rx,Input::Action(action.into()))?; }
                    }
                }
                10 => {
                    dispatch_click(&a,a.invoke_qa_s18_x(6),a.invoke_qa_s18_y(6))?;
                    require((a.get_qa_s18_sidebar_width()-50.).abs()<1.,"Sidebar não recolheu.")?;
                }
                11 => {
                    click(&a,6)?;require(a.get_qa_sidebar_popup()==1,"Seletor inacessível na sidebar recolhida.")?;
                    key(&a,slint::platform::Key::DownArrow);key(&a,slint::platform::Key::Return);
                    expect(&rx,Input::Recent(0))?;
                    click(&a,7)?;key(&a,slint::platform::Key::DownArrow);key(&a,slint::platform::Key::DownArrow);
                    key(&a,slint::platform::Key::Return);expect(&rx,Input::Close)?;
                }
                12 => {
                    dispatch_click(&a,a.invoke_qa_s18_x(6),a.invoke_qa_s18_y(6))?;
                    require(a.get_qa_s18_sidebar_width()>125.,"Sidebar não restaurou largura.")?;
                }
                13 => {
                    report["modes"][mode]["pass"]=true.into();
                    if mode=="full" {
                        fs::write("s18-sidebar.json",serde_json::to_vec_pretty(&report)?)?;
                        fs::write("s18-sidebar.ok","Sidebar QA concluído.")?;
                        slint::quit_event_loop()?;
                    }
                }
                _=>unreachable!(),
            }
            Ok(())
        })();
        if let Err(err)=passed {
            *failed.borrow_mut()=Some(format!("Sidebar {mode}, etapa {}: {err}",i%STEPS));
            let _=slint::quit_event_loop();
        }
    });
    a.run()?;
    if let Some(error)=failure.borrow_mut().take() {return Err(error.into());}
    require(Path::new("s18-sidebar.ok").is_file(),"QA sidebar não produziu confirmação.")
}
