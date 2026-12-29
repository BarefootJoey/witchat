//! A menu that floats where the right-click happened, over the whole
//! window, as a desktop context menu does. iced 0.13 has none, and the
//! OS menu would need GTK on Linux, so witchat draws its own.
//!
//! [`RightPressAt`] wraps the window's root so the click is reported in
//! window coordinates: a widget inside the scrolled sidebar would see
//! coordinates shifted by the scroll.

use super::Message;
use crate::theme;
use iced::advanced::layout::{self, Layout};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{overlay, renderer, Clipboard, Shell};
use iced::event::{self, Event};
use iced::widget::{column, container, mouse_area, opaque, stack, Space};
use iced::{mouse, Element, Length, Padding, Point, Rectangle, Size, Vector};

/// The menu's width, about a Windows 11 context menu's.
pub(super) const MENU_WIDTH: f32 = 200.0;
/// One entry's height: 13 px text with 6 px above and below, plus spacing.
const ROW_HEIGHT: f32 = 30.0;
/// The menu's own padding, top plus bottom.
const MENU_PADDING: f32 = 8.0;
/// Room kept between the menu and the window's edge.
const EDGE: f32 = 4.0;

/// Where the menu's top-left corner goes: at the pointer, moved left or
/// up when it would run past the window's right or bottom edge, and
/// never above or left of the window.
pub(super) fn place(at: Point, window: Size, rows: usize) -> Point {
    let height = rows as f32 * ROW_HEIGHT + MENU_PADDING;
    let x = at.x.min(window.width - MENU_WIDTH - EDGE).max(0.0);
    let y = at.y.min(window.height - height - EDGE).max(0.0);
    Point::new(x, y)
}

/// The window's content with `menu` floating at `corner`. A click or
/// right-click outside the menu sends `close`.
pub(super) fn layer<'a>(
    base: Element<'a, Message>,
    menu: Vec<Element<'a, Message>>,
    corner: Point,
    close: Message,
) -> Element<'a, Message> {
    let panel = container(column(menu).spacing(2)).padding(4).width(MENU_WIDTH).style(theme::float_menu);
    let placed = container(opaque(panel))
        .padding(Padding { top: corner.y, left: corner.x, right: 0.0, bottom: 0.0 })
        .width(Length::Fill)
        .height(Length::Fill);
    let backdrop = mouse_area(Space::new(Length::Fill, Length::Fill)).on_press(close.clone()).on_right_press(close);
    stack![base, backdrop, placed].into()
}

/// Where a right-press inside `bounds` happened; nothing for any other
/// event or a press outside.
fn right_press_at(event: &Event, cursor: mouse::Cursor, bounds: Rectangle) -> Option<Point> {
    match event {
        Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)) => cursor.position_over(bounds),
        _ => None,
    }
}

/// Reports every right-press inside it, in window coordinates, before
/// its content sees the press; the content then handles it as usual.
pub(super) struct RightPressAt<'a> {
    content: Element<'a, Message>,
    on_press: fn(Point) -> Message,
}

impl<'a> RightPressAt<'a> {
    pub(super) fn new(content: Element<'a, Message>, on_press: fn(Point) -> Message) -> Self {
        Self { content, on_press }
    }
}

impl<'a> Widget<Message, iced::Theme, iced::Renderer> for RightPressAt<'a> {
    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn layout(&self, tree: &mut Tree, renderer: &iced::Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget().layout(tree, renderer, limits)
    }

    fn operate(&self, tree: &mut Tree, layout: Layout<'_>, renderer: &iced::Renderer, operation: &mut dyn Operation) {
        self.content.as_widget().operate(tree, layout, renderer, operation);
    }

    fn on_event(
        &mut self,
        tree: &mut Tree,
        event: Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) -> event::Status {
        if let Some(at) = right_press_at(&event, cursor, layout.bounds()) {
            shell.publish((self.on_press)(at));
        }
        self.content.as_widget_mut().on_event(tree, event, layout, cursor, renderer, clipboard, shell, viewport)
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut iced::Renderer,
        theme: &iced::Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        self.content.as_widget().draw(tree, renderer, theme, style, layout, cursor, viewport);
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, iced::Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(tree, layout, renderer, translation)
    }
}

impl<'a> From<RightPressAt<'a>> for Element<'a, Message> {
    fn from(widget: RightPressAt<'a>) -> Self {
        Element::new(widget)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Size = Size { width: 1100.0, height: 720.0 };

    #[test]
    fn only_a_right_press_inside_reports_where_it_was() {
        let bounds = Rectangle::new(Point::ORIGIN, WINDOW);
        let at = Point::new(40.0, 50.0);
        let inside = mouse::Cursor::Available(at);
        let right = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right));
        let left = Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left));
        assert_eq!(right_press_at(&right, inside, bounds), Some(at));
        assert_eq!(right_press_at(&left, inside, bounds), None);
        assert_eq!(right_press_at(&right, mouse::Cursor::Available(Point::new(2000.0, 5.0)), bounds), None);
        assert_eq!(right_press_at(&right, mouse::Cursor::Unavailable, bounds), None);
    }

    #[test]
    fn the_menu_opens_at_the_pointer_when_it_fits() {
        assert_eq!(place(Point::new(120.0, 300.0), WINDOW, 3), Point::new(120.0, 300.0));
    }

    #[test]
    fn the_menu_moves_left_and_up_to_stay_inside_the_window() {
        let corner = place(Point::new(1090.0, 710.0), WINDOW, 3);
        let height = 3.0 * ROW_HEIGHT + MENU_PADDING;
        assert_eq!(corner, Point::new(WINDOW.width - MENU_WIDTH - EDGE, WINDOW.height - height - EDGE));
    }

    #[test]
    fn a_window_smaller_than_the_menu_pins_it_to_the_top_left() {
        assert_eq!(place(Point::new(50.0, 50.0), Size::new(100.0, 60.0), 3), Point::ORIGIN);
    }

    #[test]
    fn more_rows_move_the_menu_further_up_near_the_bottom() {
        let at = Point::new(10.0, 700.0);
        assert!(place(at, WINDOW, 4).y < place(at, WINDOW, 2).y);
    }
}
