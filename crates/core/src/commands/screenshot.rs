use crate::{
    AdapterError, AppError, ErrorCode,
    adapter::{PlatformAdapter, ScreenshotTarget},
};
use base64::Engine;
use serde_json::{Value, json};
use std::path::PathBuf;

pub struct ScreenshotArgs {
    pub app: Option<String>,
    pub window_id: Option<String>,
    pub screen: Option<usize>,
    pub output_path: Option<PathBuf>,
}

pub fn execute(args: ScreenshotArgs, adapter: &dyn PlatformAdapter) -> Result<Value, AppError> {
    let deadline = crate::Deadline::standard()?;
    let target = resolve_target(&args, adapter, deadline)?;
    let buf = adapter.screenshot(target, deadline)?;

    if let Some(path) = args.output_path {
        crate::refs::write_user_file(&path, &buf.data)
            .map_err(|error| crate::refs::unwritable_output("the screenshot", &path, error))?;
        Ok(json!({
            "path": path.to_string_lossy(),
            "format": buf.format.as_str(),
            "width": buf.width,
            "height": buf.height,
            "scale_factor": buf.scale_factor
        }))
    } else {
        let encoded = base64::engine::general_purpose::STANDARD.encode(&buf.data);
        Ok(json!({
            "data": encoded,
            "format": buf.format.as_str(),
            "width": buf.width,
            "height": buf.height,
            "scale_factor": buf.scale_factor
        }))
    }
}

fn resolve_target(
    args: &ScreenshotArgs,
    adapter: &dyn PlatformAdapter,
    deadline: crate::Deadline,
) -> Result<ScreenshotTarget, AppError> {
    if args.screen.is_some() && (args.app.is_some() || args.window_id.is_some()) {
        return Err(AppError::invalid_input_with_suggestion(
            "--screen cannot be combined with --app or --window-id",
            "Choose exactly one display target or one app/window target.",
        ));
    }
    if let Some(screen) = args.screen {
        let displays = adapter.list_displays(deadline).map_err(AppError::from)?;
        if screen >= displays.len() {
            return Err(AppError::Adapter(
                AdapterError::new(
                    ErrorCode::InvalidArgs,
                    format!(
                        "Display index {screen} out of range; {} display(s) available",
                        displays.len()
                    ),
                )
                .with_suggestion(
                    "Run 'list-displays' to see the display indexes this session has, then use one of them",
                )
                .with_details(json!({
                    "display_count": displays.len(),
                    "display_ids": displays.iter().map(|display| display.id.clone()).collect::<Vec<_>>()
                }))
                .with_disposition(crate::DeliverySemantics::not_delivered()),
            ));
        }
        return Ok(ScreenshotTarget::Display {
            index: screen,
            expected: displays[screen].clone(),
        });
    }

    if args.window_id.is_some() || args.app.is_some() {
        let window = crate::system::scoped_window::resolve_scoped_window(
            args.window_id.as_deref(),
            args.app.as_deref(),
            adapter,
            deadline,
        )?;
        require_process_identity(&window)?;
        return Ok(ScreenshotTarget::ExactWindow(window));
    }

    Ok(ScreenshotTarget::FullScreen)
}

fn require_process_identity(window: &crate::WindowInfo) -> Result<(), AppError> {
    if window
        .process_instance
        .as_deref()
        .is_some_and(|instance| !instance.is_empty())
    {
        return Ok(());
    }
    Err(AppError::Adapter(
        AdapterError::new(
            ErrorCode::ActionNotSupported,
            "Matching window has incomplete process identity",
        )
        .with_suggestion("Refresh the target with 'list-windows', then retry")
        .with_disposition(crate::DeliverySemantics::not_delivered()),
    ))
}
