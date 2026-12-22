//! Responsive editor, preview and transcript proof. Synthetic fixture only.
use crate::{App, Result, State, snapshot_size};
use serde_json::{Value, json};
use slint::{ComponentHandle, Model, Timer, TimerMode, winit_030::WinitWindowAccessor};
use std::{
    cell::RefCell,
    fs,
    rc::Rc,
    time::{Duration, Instant},
};
const PROMPT: &str =
    "Quais são as formas e as cores à esquerda e à direita?\nResponda em português em duas linhas.";
const REPLY: &str = "ESQUERDA: círculo azul.\n\nDIREITA: quadrado vermelho.";
const SIZES: [(&str, u32, u32); 6] = [
    ("1070", 1070, 740),
    ("760", 760, 575),
    ("1280", 1280, 800),
    ("wide", 1900, 900),
    ("max", 0, 0),
    ("full", 0, 0),
];

fn assert_case(a: &App, name: &str, active: bool, attached: bool) -> Result<Value> {
    let dims = snapshot_size(a, &format!("visao-layout-{name}.png"))?;
    let b: Vec<f32> = a.invoke_qa_vision_layout_boxes().iter().collect();
    let pane = crate::center_box(a, 0)?;
    let [
        top,
        height,
        preview_top,
        preview_h,
        editor_top,
        visible_h,
        text_h,
        natural_h,
        tool_top,
        editor_w,
        feed_top,
        feed_h,
        messages_h,
        left,
        width,
        action_left,
        action_top,
        action_h,
        editor_left,
    ]: [f32; 19] = b.as_slice().try_into()?;
    let inset = if a.window().size().width as f32 / a.window().scale_factor() < 940. {
        8.
    } else {
        12.
    };
    if (left + width / 2. - (pane[0] + pane[2] / 2.)).abs() > 0.8
        || width > 780.6
        || visible_h < 38.
        || natural_h < 32.
        || visible_h + 1.0 < natural_h
        || text_h + 1.0 < natural_h
        || editor_top + visible_h > tool_top + 1.0
        || action_left + 76. > left + width + 0.5
        || action_top + action_h > top + height + 0.75
    {
        return Err(format!(
            "{name}: editor, controles ou centro fora dos limites {b:?}, painel: {pane:?}"
        )
        .into());
    }
    if attached {
        if preview_h < 58.
            || editor_top < preview_top + preview_h + 3.
            || (editor_left - (left + inset)).abs() > 1.
            || (editor_w - (width - 2. * inset)).abs() > 1.
            || action_top < editor_top + visible_h
            || a.get_qa_vision_opacity() < 0.99
        {
            return Err(format!(
                "{name}: miniatura fora de ordem, ações ou largura incorretas: {b:?}"
            )
            .into());
        }
    } else if preview_h > 0.5
        || a.get_qa_vision_opacity() > 0.01
        || (height - (if inset == 8. { 98. } else { 116. })).abs() > 0.75
    {
        return Err(format!("{name}: deixou faixa ou mudou altura sem anexo: {b:?}").into());
    }
    if active {
        let rows = a.get_turns();
        if rows.row_count() != 2
            || rows.row_data(0).is_none_or(|r| !r.body.contains(PROMPT))
            || rows
                .row_data(1)
                .is_none_or(|r| !r.body.contains("DIREITA: quadrado vermelho."))
            || feed_top + feed_h > top + 1.0
            || messages_h > feed_h + 1.0
            || feed_h <= 90.
        {
            return Err(format!("{name}: conteúdo de conversa cortado ou ausente: {b:?}").into());
        }
    } else if !a.get_qa_home_screen() || !a.get_qa_composer_docked() || a.get_turns().row_count() != 0 {
        return Err(format!("{name}: compositor vazio deixou de ficar no rodapé.").into());
    }
    Ok(
        json!({"case":name,"px":dims,"center":left+width/2.,"composer_width":width,
        "editor_height":visible_h,"editor_natural":natural_h,"editor_width":editor_w,
        "editor_top":editor_top,"preview_bottom":preview_top+preview_h,"transcript_height":messages_h,
        "transcript_view":feed_h,"no_send":!a.get_working()}),
    )
}

pub fn run(a: &App, mut state: State) -> Result<()> {
    let source = std::env::current_dir()?.join("formas.png");
    a.set_qa_disable_vision_motion(true);
    a.set_vision_ready(true);
    a.set_online(true);
    a.set_agent(false);
    a.show()?;
    let weak = a.as_weak();
    let note = Rc::new(RefCell::new(None::<Result<Vec<Value>>>));
    let result = note.clone();
    let timer = Timer::default();
    let mut local = Vec::new();
    let mut size_index = 0;
    let mut waiting = None::<Instant>;
    timer.start(TimerMode::Repeated, Duration::from_millis(65), move || {
        let Some(a) = weak.upgrade() else {
            return;
        };
        let test = (|| -> Result<bool> {
            let (label, w, h) = SIZES[size_index];
            if waiting.is_none() {
                if label == "max" {
                    a.window().set_maximized(true);
                } else if label == "full" {
                    a.window().set_fullscreen(true);
                } else {
                    a.window()
                        .set_size(slint::LogicalSize::new(w as f32, h as f32));
                }
                waiting = Some(Instant::now());
                return Ok(false);
            }
            let size = a.window().size();
            let sc = a.window().scale_factor();
            let maxed = a
                .window()
                .with_winit_window(|w| w.is_maximized())
                .unwrap_or(false);
            let size_ready = if label == "max" {
                maxed && size.width >= 3000
            } else if label == "full" {
                size.width == 3440 && size.height == 1440
            } else {
                (size.width as f32 / sc - w as f32).abs() <= 1.5
                    && (size.height as f32 / sc - h as f32).abs() <= 1.5
            };
            if !size_ready {
                if waiting.unwrap().elapsed() > Duration::from_secs(5) {
                    return Err(
                        format!("{label}: dimensão de janela não confirmada: {size:?}").into(),
                    );
                }
                return Ok(false);
            }
            for active in [false, true] {
                for attached in [false, true] {
                    state.change(&a, None)?;
                    if active {
                        state.history = vec![PROMPT.into(), REPLY.into()];
                        state.display(&a, None);
                    }
                    a.set_draft(PROMPT.into());
                    a.invoke_qa_focus_prompt();
                    if attached {
                        state.attach_selected(&a, &source)?;
                    }
                    let name = format!(
                        "{label}-{}-{}",
                        if active { "ativo" } else { "vazio" },
                        if attached { "anexo" } else { "texto" }
                    );
                    local.push(assert_case(&a, &name, active, attached)?);
                }
            }
            size_index += 1;
            waiting = None;
            Ok(size_index == SIZES.len())
        })();
        match test {
            Ok(true) => {
                *result.borrow_mut() = Some(Ok(std::mem::take(&mut local)));
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                *result.borrow_mut() = Some(Err(e));
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
    });
    slint::run_event_loop()?;
    timer.stop();
    let records = note
        .borrow_mut()
        .take()
        .ok_or("Regressão de geometria não produziu resposta.")??;
    fs::write(
        "vision-layout-proof.json",
        serde_json::to_vec_pretty(
            &json!({"pass":true,"cases":records,"fixture":"two explicit lines + two reply paragraphs"}),
        )?,
    )?;
    Ok(())
}
