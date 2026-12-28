//! The images of the site, drawn from the logo (`crate::brand`) and rasterized once:
//! the favicon, the icons of the installable app and the image shared on social
//! networks. No image file is stored in the repository.

use std::sync::OnceLock;

use resvg::{tiny_skia, usvg};

use crate::brand::{mark_svg, social_svg};

/// An image served by the site.
pub struct Image {
    pub path: &'static str,
    pub content_type: &'static str,
    make: fn() -> Vec<u8>,
    cache: OnceLock<Vec<u8>>,
}

impl Image {
    const fn new(path: &'static str, content_type: &'static str, make: fn() -> Vec<u8>) -> Image {
        Image {
            path,
            content_type,
            make,
            cache: OnceLock::new(),
        }
    }

    /// The bytes of the image, drawn the first time they are asked for.
    pub fn bytes(&'static self) -> &'static [u8] {
        self.cache.get_or_init(self.make)
    }
}

pub static IMAGES: [Image; 6] = [
    Image::new("/icons/favicon.svg", "image/svg+xml", || {
        mark_svg(64, 15.0, 1.0).into_bytes()
    }),
    Image::new("/icons/icon-192.png", "image/png", || {
        png(&mark_svg(192, 15.0, 1.0))
    }),
    Image::new("/icons/icon-512.png", "image/png", || {
        png(&mark_svg(512, 15.0, 1.0))
    }),
    // The system cuts its own shape out of a maskable icon: no corners, and the
    // letter inside the safe zone.
    Image::new("/icons/icon-maskable-512.png", "image/png", || {
        png(&mark_svg(512, 0.0, 0.72))
    }),
    Image::new("/icons/apple-touch-icon.png", "image/png", || {
        png(&mark_svg(180, 0.0, 0.82))
    }),
    Image::new("/icons/social.png", "image/png", || png(&social_svg())),
];

/// Rasterizes an SVG document at its own size.
fn png(svg: &str) -> Vec<u8> {
    let (options, resolvers) = (usvg::Options::default(), usvg::Resolvers::default());
    let tree = usvg::Tree::from_str(svg, &options, &resolvers).expect("a valid SVG");
    let size = tree.size().to_int_size();
    let mut pixmap = tiny_skia::Pixmap::new(size.width(), size.height()).expect("a size");
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    pixmap.encode_png().expect("a PNG")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_are_drawn_at_their_size() {
        for image in &IMAGES {
            let bytes = image.bytes();
            if image.content_type == "image/svg+xml" {
                assert!(bytes.starts_with(b"<svg"));
                continue;
            }
            assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"), "{}", image.path);
            // The width and the height follow the IHDR chunk header.
            let width = u32::from_be_bytes(bytes[16..20].try_into().unwrap());
            let height = u32::from_be_bytes(bytes[20..24].try_into().unwrap());
            let expected = match image.path {
                "/icons/icon-192.png" => (192, 192),
                "/icons/apple-touch-icon.png" => (180, 180),
                "/icons/social.png" => (1200, 630),
                _ => (512, 512),
            };
            assert_eq!((width, height), expected, "{}", image.path);
        }
    }
}
