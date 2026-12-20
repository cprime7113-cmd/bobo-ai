//! Manual Winit drop gate for a single synthetic file in the disposable vision fixture.
use crate::{App, Event, Result};
use slint::{Timer, TimerMode};
use std::{
    cell::RefCell,
    fs,
    path::Path,
    rc::Rc,
    sync::mpsc,
    time::{Duration, Instant},
};
pub fn position_on_right(window: &slint::Window) {
    use slint::winit_030::WinitWindowAccessor;
    let position = window
        .with_winit_window(|native| {
            let m = native.current_monitor()?;
            let o = m.position();
            let screen = m.size();
            let own = native.outer_size();
            if screen.width < own.width + 520 {
                return None;
            }
            Some(slint::PhysicalPosition::new(
                o.x + screen.width.saturating_sub(own.width + 55) as i32,
                o.y + 130,
            ))
        })
        .flatten();
    if let Some(position) = position {
        window.set_position(position);
    }
}
pub fn show_for(duration: Duration) -> Result<()> {
    Timer::single_shot(duration, || {
        let _ = slint::quit_event_loop();
    });
    slint::run_event_loop()?;
    Ok(())
}
pub fn wait(a: &App, file: &Path) -> Result<Event> {
    let (tx, rx) = mpsc::channel();
    crate::vision::connect_drop(a, tx);
    let timer = Timer::default();
    let start = Instant::now();
    let result = Rc::new(RefCell::new(None::<Result<Event>>));
    let shared = result.clone();
    let expected = file.to_owned();
    let bounds = crate::center_box(a, 1)?;
    fs::write(
        "visao-drop.ready.json",
        serde_json::to_vec_pretty(
            &serde_json::json!({"expected":file,"composer_logical":bounds,"mode":"native-winit-drop","pid":std::process::id()}),
        )?,
    )?;
    timer.start(TimerMode::Repeated, Duration::from_millis(50), move || {
        if let Ok(event) = rx.try_recv() {
            if let Event::DropImage(ref path) = event {
                // Do not open even an accidentally dropped personal file in this test.
                if !path
                    .to_string_lossy()
                    .eq_ignore_ascii_case(&expected.to_string_lossy())
                {
                    return;
                }
                *shared.borrow_mut() = Some(Ok(event));
                let _ = slint::quit_event_loop();
            }
        } else if start.elapsed() > Duration::from_secs(165) {
            *shared.borrow_mut() = Some(Err(
                "O QA não recebeu um arquivo sintético solto no compositor.".into(),
            ));
            let _ = slint::quit_event_loop();
        }
    });
    slint::run_event_loop()?;
    timer.stop();
    result
        .borrow_mut()
        .take()
        .unwrap_or_else(|| Err("A janela de QA encerrou antes de receber o arquivo.".into()))
}
