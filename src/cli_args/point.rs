use agent_desktop_core::AppError;

/// Parses an `x,y` point, refusing a shape that is not exactly two finite
/// numbers.
pub(crate) fn parse_xy(s: &str) -> Result<(f64, f64), AppError> {
    let (x_raw, y_raw) = s.split_once(',').ok_or_else(|| {
        AppError::invalid_input("Invalid coordinates. Expected format: x,y (e.g., 500,300)")
    })?;
    if y_raw.contains(',') {
        return Err(AppError::invalid_input(
            "Invalid coordinates. Expected exactly one comma",
        ));
    }
    let x: f64 = x_raw
        .trim()
        .parse()
        .map_err(|_| AppError::invalid_input("Invalid x coordinate"))?;
    let y: f64 = y_raw
        .trim()
        .parse()
        .map_err(|_| AppError::invalid_input("Invalid y coordinate"))?;
    if !x.is_finite() || !y.is_finite() {
        return Err(AppError::invalid_input(
            "Coordinates must be finite numbers",
        ));
    }
    Ok((x, y))
}
