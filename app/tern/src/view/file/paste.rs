//! Pastes into a rendered Markdown view: the clipboard's Markdown in place of
//! its plain text, and an image, saved beside its document (a note's: kept
//! with it by its host's hub) and linked there.

use stencil_editor::{FileHandle, markdown::MarkdownHandle};

use super::*;

/// The active file's mounted Markdown editor and its file policy owner.
fn markdown(app: &Tern) -> Option<(FileHandle, MarkdownHandle)> {
	let file = file_handle(app, app.session.focus_id()?)?;
	Some((file, file.view(&app.ui)?.markdown()?))
}

/// Whether the focused rendered Markdown view takes copied Markdown in
/// place of plain text ([`pasted_markdown`]).
pub fn takes_markdown(app: &Tern) -> bool {
	markdown(app).is_some_and(|(_, md)| {
		md.view(&app.ui)
			.is_some_and(|view| view.takes_markdown(&app.ui))
	})
}

/// Whether the keyboard is in a note's text, rendered or its source: an image
/// pasted there goes into the note, or an error message says why not
/// ([`paste_markdown_image`]).
pub fn takes_image(app: &Tern) -> bool {
	focused_note(app).is_some_and(|id| editing(app, id))
}

/// The focused block, when it shows a note.
fn focused_note(app: &Tern) -> Option<u64> {
	app.session
		.focus_id()
		.filter(|&id| shown_note(app, id).is_some())
}

/// The Markdown the focused Markdown view pastes from `clipboard`, if any.
///
/// The Markdown `clipboard` holds ([`stencil_ui::MARKDOWN_FLAVOR`]: what
/// copying rendered Markdown puts beside its plain text) when the focused
/// rendered Markdown view takes Markdown
/// ([`stencil_editor::markdown::MarkdownEditor::takes_markdown`]): what it
/// pastes in place of the text, so copied formatting pastes back.
pub fn pasted_markdown(app: &Tern, clipboard: &dyn stencil_window::Clipboard) -> Option<String> {
	if !takes_markdown(app) {
		return None;
	}
	clipboard
		.flavors(&[stencil_ui::MARKDOWN_FLAVOR])
		.into_iter()
		.find_map(|(_, bytes)| String::from_utf8(bytes).ok())
		.filter(|text| !text.is_empty())
}

/// Pastes clipboard `image` into the focused rendered Markdown view.
///
/// The view takes the paste (a paste without text) and asks for the image
/// ([`EditorPolicy::paste_image`](stencil_editor::EditorPolicy::paste_image)),
/// which is saved beside the document, or with the note, and inserted. A note
/// that cannot take it (it shows its source, it is read-only) says so. Returns
/// whether such a view has focus.
pub fn paste_markdown_image(app: &mut Tern, image: stencil_window::Image) -> bool {
	let note = focused_note(app);
	if note.is_some_and(|id| !rendered(app, id) && editing(app, id)) {
		note_image_failed(app);
		return true;
	}
	let Some((handle, _)) = markdown(app) else {
		return false;
	};
	app.ui
		.set_state(handle.root(), super::editor_host::PendingPastedImage(image));
	app.ui
		.handle_input(stencil_ui::InputEvent::Paste(String::new()));
	let unclaimed = app
		.ui
		.take_state::<super::editor_host::PendingPastedImage>(handle.root())
		.is_some();
	if unclaimed && note.is_some_and(|id| editing(app, id)) {
		note_image_failed(app);
	}
	true
}

/// The note file block `id` shows, if any.
pub(super) fn shown_note(app: &Tern, id: u64) -> Option<FileRef> {
	let file = &app.session.pane(id).and_then(Pane::file)?.file;
	file.is_note().then(|| file.clone())
}

/// Whether file block `id` shows its rendered view.
fn rendered(app: &Tern, id: u64) -> bool {
	file_handle(app, id)
		.and_then(|handle| handle.view(&app.ui))
		.is_some_and(|view| view.mode() == Mode::Rendered)
}

/// Whether the keyboard is in file block `id`'s text.
fn editing(app: &Tern, id: u64) -> bool {
	file_handle(app, id)
		.and_then(|handle| handle.view(&app.ui))
		.is_some_and(|view| view.editing(&app.ui))
}

/// Says a pasted image did not go into its note.
fn note_image_failed(app: &mut Tern) {
	stencil_kit::toast_level(
		&mut app.ui,
		stencil_kit::ToastLevel::Error,
		&stencil_i18n::tr!("files_carly.file_editor_host.the_pasted_image_can_t_be_saved_here"),
		"",
	);
}

/// Saves the pasted image of block `id` beside its document as
/// `<doc-stem>-<n>.png` (the first free `n`): its name, relative to the
/// document. `None` for notes ([`save_with_note`]) and documents not on this
/// machine or not saved yet.
#[cfg(native)]
pub(super) fn save_pasted(app: &Tern, id: u64, image: &stencil_window::Image) -> Option<String> {
	let block = app.session.pane(id).and_then(Pane::file)?;
	let path = &block.file.path;
	if block.is_note() || path.is_empty() || !crate::session::hosts::on_this_machine(block.file.host)
	{
		return None;
	}
	let dir = block.file.dir();
	let stem = path.file_stem()?.to_string_lossy().into_owned();
	let mut png = Vec::new();
	stencil_image::encode_png(image.width, image.height, &image.pixels, &mut png)
		.inspect_err(|error| tracing::warn!(%error, "pasted image not encoded"))
		.ok()?;
	let name = (1..=i32::MAX)
		.map(|n| format!("{stem}-{n}.png"))
		.find(|name| !dir.join(name).exists())?;
	std::fs::write(dir.join(&name), png)
		.inspect_err(|error| tracing::warn!(%error, %name, "pasted image not saved"))
		.ok()?;
	Some(name)
}

/// `image` as a PNG a note's hub takes ([`wire::MAX_NOTE_IMAGE_BYTES`]), or
/// why not.
#[cfg(native)]
fn note_png(image: &stencil_window::Image) -> std::io::Result<Vec<u8>> {
	let mut png = Vec::new();
	stencil_image::encode_png(image.width, image.height, &image.pixels, &mut png)?;
	if png.len() > wire::MAX_NOTE_IMAGE_BYTES {
		return Err(std::io::Error::from(std::io::ErrorKind::FileTooLarge));
	}
	Ok(png)
}

/// Sends pasted `image`, encoded off the window's thread, to the hub keeping
/// `note`, which block `id` shows; [`note_image_saved`] hears whether it is
/// there to link to.
#[cfg(native)]
pub(super) fn save_with_note(app: &mut Tern, id: u64, note: FileRef, image: stencil_window::Image) {
	worker_io(
		app,
		ReadOwner::Viewer(id),
		move || note_png(&image),
		move |app, png| match png {
			// Closed meanwhile: nowhere to link it.
			_ if app.session.pane(id).is_none() => {},
			Ok(png) => {
				let ticket = app.files.client.save_note_image(&note, png.into());
				app.files.note_images.push((ticket, id, note));
			},
			Err(error) => {
				tracing::warn!(id, %error, "pasted image not encoded for its note");
				note_image_failed(app);
			},
		},
	);
}

/// The hub answered [`save_with_note`]'s `ticket`: links the image it kept
/// as `name` at the note's caret, or says it could not. Returns whether
/// `ticket` was such an image.
pub(super) fn note_image_saved(app: &mut Tern, ticket: u64, name: Option<&str>) -> bool {
	let Some(at) = app
		.files
		.note_images
		.iter()
		.position(|(t, ..)| *t == ticket)
	else {
		return false;
	};
	let (_, id, note) = app.files.note_images.swap_remove(at);
	// Closed meanwhile: nowhere to link it.
	if app.session.pane(id).is_none() {
		return true;
	}
	// The block may show another file, or the note's source, by now; a Save
	// As under way has read the text, so the new file would miss the image.
	let saving_as = app
		.files
		.doc_of_block(id)
		.is_some_and(|d| d.save_as == SaveAs::Pending);
	let linked = name.is_some_and(|name| {
		!saving_as
			&& shown_note(app, id).as_ref() == Some(&note)
			&& rendered(app, id)
			&& super::editor_host::insert_image(app, id, name)
	});
	if !linked {
		note_image_failed(app);
	}
	true
}

/// How a document in folder `dir` links to `path`: relative to `dir`
/// (`img/a.png`, `../b.pdf`) when both are absolute and share more than
/// the root, else `None` (the path as given).
pub(super) fn relative_link(dir: &Path, path: &Path) -> Option<String> {
	use std::path::Component;
	if !dir.is_absolute() || !path.is_absolute() {
		return None;
	}
	let from: Vec<Component<'_>> = dir.components().collect();
	let to: Vec<Component<'_>> = path.components().collect();
	let common = from.iter().zip(&to).take_while(|(a, b)| a == b).count();
	if !from[..common]
		.iter()
		.any(|c| matches!(c, Component::Normal(_)))
	{
		return None;
	}
	let mut parts: Vec<String> = vec![String::from(".."); from.len() - common];
	parts.extend(
		to[common..]
			.iter()
			.map(|c| c.as_os_str().to_string_lossy().into_owned()),
	);
	Some(parts.join("/"))
}
