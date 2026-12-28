use agent_desktop_core::{AdapterError, CursorOverlayStyle, Point as CursorPoint};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{ConnectionExt as _, SK, SO};
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

use super::{checked, error, replied};

const CARET_WIDTH: u16 = 2;

/// One override-redirect ARGB window on its own X connection, so the server
/// destroys it when the connection ends, however the process ends.
pub(in crate::system::overlay) struct Overlay {
    connection: RustConnection,
    window: Window,
    pub(in crate::system::overlay) point: CursorPoint,
}

/// What a window shows: a filled outline over a `width` by `height` pixmap.
/// The window takes the polygon's silhouette, so nothing else is drawn on.
pub(in crate::system::overlay) struct Shape {
    pub(in crate::system::overlay) polygon: Vec<Point>,
    pub(in crate::system::overlay) width: u16,
    pub(in crate::system::overlay) height: u16,
    pub(in crate::system::overlay) fill: [f64; 3],
    pub(in crate::system::overlay) rim: [f64; 3],
}

impl Overlay {
    /// Creates the window unmapped, tagged with `owner` so stacking and
    /// capture can tell it from an application's window.
    pub(in crate::system::overlay) fn open(
        display: &str,
        owner: &[u8],
    ) -> Result<Self, AdapterError> {
        let (connection, index) = super::connect(display)?;
        let screen = &connection.setup().roots[index];
        let argb_visual = super::visual::argb_visual(&connection, index)?;
        let visual = screen
            .allowed_depths
            .iter()
            .filter(|depth| depth.depth == 32)
            .flat_map(|depth| &depth.visuals)
            .find(|visual| {
                visual.class == VisualClass::TRUE_COLOR
                    && visual.visual_id == argb_visual
                    && visual.red_mask == 0xff0000
                    && visual.green_mask == 0xff00
                    && visual.blue_mask == 0xff
            })
            .ok_or_else(|| {
                AdapterError::not_supported("X11 cursor overlay needs an ARGB visual")
            })?;
        let colormap = connection.generate_id().map_err(error)?;
        checked(connection.create_colormap(
            ColormapAlloc::NONE,
            colormap,
            screen.root,
            visual.visual_id,
        ))?;
        let window = connection.generate_id().map_err(error)?;
        checked(
            connection.create_window(
                32,
                window,
                screen.root,
                0,
                0,
                32,
                40,
                0,
                WindowClass::INPUT_OUTPUT,
                visual.visual_id,
                &CreateWindowAux::new()
                    .colormap(colormap)
                    .border_pixel(0)
                    .background_pixel(0)
                    .override_redirect(1),
            ),
        )?;
        checked(connection.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"agent-desktop cursor overlay",
        ))?;
        let atom = replied(connection.intern_atom(false, super::OWNER))?.atom;
        checked(connection.change_property8(
            PropMode::REPLACE,
            window,
            atom,
            AtomEnum::STRING,
            owner,
        ))?;
        checked(connection.shape_rectangles(
            SO::SET,
            SK::INPUT,
            ClipOrdering::UNSORTED,
            window,
            0,
            0,
            &[],
        ))?;
        let pointer = replied(connection.query_pointer(screen.root))?;
        Ok(Self {
            connection,
            window,
            point: CursorPoint {
                x: f64::from(pointer.root_x),
                y: f64::from(pointer.root_y),
            },
        })
    }

    /// Moves the window to `point`, above its siblings, and maps it. Returns
    /// once the server has handled the requests.
    pub(in crate::system::overlay) fn place(
        &mut self,
        point: CursorPoint,
    ) -> Result<(), AdapterError> {
        self.point = point;
        let connection = &self.connection;
        checked(
            connection.configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .x(self.point.x.round() as i32)
                    .y(self.point.y.round() as i32)
                    .stack_mode(StackMode::ABOVE),
            ),
        )?;
        self.set_mapped(true)
    }

    pub(in crate::system::overlay) fn set_mapped(&self, mapped: bool) -> Result<(), AdapterError> {
        let connection = &self.connection;
        if mapped {
            checked(connection.map_window(self.window))?;
        } else {
            checked(connection.unmap_window(self.window))?;
        }
        replied(connection.get_input_focus())?;
        Ok(())
    }

    /// Destroys the window and returns once the server has done so.
    pub(in crate::system::overlay) fn destroy(self) -> Result<(), AdapterError> {
        checked(self.connection.destroy_window(self.window))?;
        replied(self.connection.get_input_focus())?;
        Ok(())
    }

    pub(in crate::system::overlay) fn paint(&self, shape: &Shape) -> Result<(), AdapterError> {
        let connection = &self.connection;
        let (width, height, polygon) = (shape.width, shape.height, &shape.polygon);
        let pixmap = connection.generate_id().map_err(error)?;
        checked(connection.create_pixmap(32, pixmap, self.window, width, height))?;
        let gc = connection.generate_id().map_err(error)?;
        checked(connection.create_gc(gc, pixmap, &CreateGCAux::new().foreground(0)))?;
        checked(connection.poly_fill_rectangle(
            pixmap,
            gc,
            &[Rectangle {
                x: 0,
                y: 0,
                width,
                height,
            }],
        ))?;
        let color = |rgb: [f64; 3]| {
            0xff000000
                | ((rgb[0] * 255.0).round() as u32) << 16
                | ((rgb[1] * 255.0).round() as u32) << 8
                | (rgb[2] * 255.0).round() as u32
        };
        connection
            .change_gc(gc, &ChangeGCAux::new().foreground(color(shape.fill)))
            .map_err(error)?;
        checked(connection.fill_poly(
            pixmap,
            gc,
            PolyShape::NONCONVEX,
            CoordMode::ORIGIN,
            polygon,
        ))?;
        let mut outline = polygon.clone();
        outline.push(polygon[0]);
        connection
            .change_gc(gc, &ChangeGCAux::new().foreground(color(shape.rim)))
            .map_err(error)?;
        checked(connection.poly_line(CoordMode::ORIGIN, pixmap, gc, &outline))?;
        checked(
            connection.configure_window(
                self.window,
                &ConfigureWindowAux::new()
                    .width(u32::from(width))
                    .height(u32::from(height)),
            ),
        )?;
        checked(connection.change_window_attributes(
            self.window,
            &ChangeWindowAttributesAux::new().background_pixmap(pixmap),
        ))?;
        checked(connection.shape_rectangles(
            SO::SET,
            SK::BOUNDING,
            ClipOrdering::UNSORTED,
            self.window,
            0,
            0,
            &silhouette(polygon, height),
        ))?;
        checked(connection.clear_area(false, self.window, 0, 0, 0, 0))?;
        checked(connection.free_gc(gc))?;
        checked(connection.free_pixmap(pixmap))?;
        Ok(())
    }
}

impl Shape {
    /// The arrow, scaled by the style's size.
    pub(in crate::system::overlay) fn arrow(style: &CursorOverlayStyle) -> Self {
        let scale = style.size();
        let polygon = [
            (0., 0.),
            (0., 24.),
            (6., 18.),
            (11., 29.),
            (16., 26.),
            (11., 16.),
            (21., 16.),
        ]
        .into_iter()
        .map(|(x, y)| Point {
            x: (x * scale) as i16,
            y: (y * scale) as i16,
        })
        .collect();
        Self {
            polygon,
            width: (24.0 * scale).ceil() as u16,
            height: (32.0 * scale).ceil() as u16,
            fill: style.fill_rgb(),
            rim: style.rim_rgb(),
        }
    }

    /// The text caret: a bar `CARET_WIDTH` wide and `height` tall in the
    /// style's accent colour.
    pub(in crate::system::overlay) fn caret(style: &CursorOverlayStyle, height: u16) -> Self {
        let (right, bottom) = (CARET_WIDTH as i16 - 1, height as i16);
        Self {
            polygon: [(0, 0), (right, 0), (right, bottom), (0, bottom)]
                .into_iter()
                .map(|(x, y)| Point { x, y })
                .collect(),
            width: CARET_WIDTH,
            height,
            fill: style.accent_rgb(),
            rim: style.accent_rgb(),
        }
    }
}

fn silhouette(polygon: &[Point], height: u16) -> Vec<Rectangle> {
    (0..height as i16)
        .filter_map(|y| {
            let mut crossings: Vec<i16> = polygon
                .iter()
                .zip(polygon.iter().cycle().skip(1))
                .filter_map(|(a, b)| {
                    if (a.y <= y && b.y > y) || (b.y <= y && a.y > y) {
                        Some(
                            (f64::from(a.x)
                                + f64::from(y - a.y) * f64::from(b.x - a.x) / f64::from(b.y - a.y))
                            .round() as i16,
                        )
                    } else {
                        None
                    }
                })
                .collect();
            crossings.sort_unstable();
            Some(Rectangle {
                x: *crossings.first()?,
                y,
                width: (crossings.last()? - crossings.first()? + 1) as u16,
                height: 1,
            })
        })
        .collect()
}
