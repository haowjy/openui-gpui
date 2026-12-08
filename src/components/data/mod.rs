//! Data display, media and overlays: `Table`/`Col`, `EditableTable` (`table`, `editable`),
//! `Tag`, `TagBlock`, `EntityList`, `ListBlock`/`ListItem` (`lists`), `ImageBlock`,
//! `ImageGallery`, `Carousel` (`media`), and `Modal` (`modal`).

mod editable;
mod lists;
pub(crate) mod media;
mod modal;
mod table;

use crate::render::Registry;

pub(crate) fn register(registry: &mut Registry) {
    table::register(registry);
    editable::register(registry);
    lists::register(registry);
    media::register(registry);
    modal::register(registry);
}
