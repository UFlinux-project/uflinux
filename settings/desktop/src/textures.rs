//! Images read through gdk-pixbuf, handed to GDK in the form it asks for.
use gtk::{gdk, prelude::*};

/// A texture for a pixbuf, without the bridge GDK deprecated at 4.20.
///
/// `Texture::for_pixbuf` is the short way and it is going away: GDK is giving up
/// the pixbuf path, so the pixels go across as a memory texture instead. An 8-bit
/// image with an alpha channel is already in the byte order GDK asks for, which is
/// what an icon theme rasterises and what a thumbnailer writes. Anything else, an
/// RGB JPEG thumbnail or a 16-bit PNG above all, is re-encoded, which is the same
/// route GDK's own bridge takes for it.
pub fn for_pixbuf(pixbuf: &gdk_pixbuf::Pixbuf) -> Result<gdk::Texture, glib::Error> {
    if pixbuf.bits_per_sample() != 8 || pixbuf.n_channels() != 4 {
        let png = pixbuf.save_to_bufferv("png", &[])?;
        return gdk::Texture::from_bytes(&glib::Bytes::from_owned(png));
    }
    let (width, height, stride) = (pixbuf.width(), pixbuf.height(), pixbuf.rowstride() as usize);
    // SAFETY: the caller decoded this pixbuf and holds it alone, its geometry is
    // read above, and nothing touches it again while the slice lives.
    let bytes = glib::Bytes::from_owned(unsafe { pixbuf.pixels().to_vec() });
    Ok(
        gdk::MemoryTexture::new(width, height, gdk::MemoryFormat::R8g8b8a8, &bytes, stride)
            .upcast(),
    )
}
