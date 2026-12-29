//! The game's resources: textures, looked up by image name or held by its objects, the image
//! primitives built from them, and the images of buttons. The game keeps its textures for
//! good, so a `Texture` stays valid once found.

use super::api::{GlColor, Ptr, Rect, api};
use super::mem::Obj;
use super::offsets::{SYSTEM_ICON, TEXTURE_H, TEXTURE_W};
use super::string::GameString;

/// The image primitives built here: untinted, opaque, unturned.
const WHITE: GlColor = GlColor::new(1.0, 1.0, 1.0, 1.0);
const OPAQUE: f32 = 1.0;
const UNTURNED: i32 = 0;

/// A texture of the game's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Texture(Obj);

impl Texture {
    pub fn ptr(self) -> Ptr {
        self.0.ptr()
    }

    /// Its size in pixels.
    pub fn size(self) -> (i32, i32) {
        (self.0.i32(TEXTURE_W), self.0.i32(TEXTURE_H))
    }

    /// A test's texture at `addr`; None for 0.
    #[cfg(test)]
    pub fn stand_in(addr: usize) -> Option<Texture> {
        // SAFETY: tests hand in an arena block or 0.
        unsafe { Obj::from_addr(addr) }.map(Texture)
    }
}

/// The texture of image `name`, as ResourceControl::GetImageId hands it out; None when the
/// game has none.
pub fn texture(name: &GameString) -> Option<Texture> {
    let a = api();
    // SAFETY: ResourceControl::GetImageId on the global resources and a std::string.
    unsafe { Obj::from_ptr((a.image_id)(a.resources as Ptr, name.as_ptr())) }.map(Texture)
}

/// The icon of `system`, a ShipSystem.
pub fn system_icon(system: Obj) -> Option<Texture> {
    system.obj(SYSTEM_ICON).map(Texture)
}

/// Builds a primitive of image `name` with its top left at (`x`, `y`) in place of the one
/// `holder` keeps at `field`, destroyed. `field` holds a primitive only `holder` owns.
pub fn replace_image_primitive(holder: Obj, field: usize, name: &GameString, x: i32, y: i32) {
    let a = api();
    // SAFETY: ResourceControl::CreateImagePrimitive on the global resources and a std::string.
    let built =
        unsafe { (a.create_image_primitive)(a.resources as Ptr, name.as_ptr(), x, y, UNTURNED, WHITE, OPAQUE, false) };
    if let Some(old) = holder.obj(field) {
        // SAFETY: a primitive `holder` holds only in this field.
        unsafe { (a.destroy_primitive)(old.ptr()) };
    }
    holder.set(field, built as usize);
}

/// Initialises `button`, a Button, with the images named `image` and their state suffixes,
/// sized `size`; frees what it held.
pub fn init_button(button: Obj, image: &GameString, size: Rect) {
    // SAFETY: Button::OnInit on a button of the game.
    unsafe { (api().button_init)(button.ptr(), image.as_ptr(), &size, &size, false) };
}
