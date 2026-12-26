//! The drawings, one module per feature.
//!
//! All parts share one pose: a head turned slightly to the viewer's right, on a
//! 240 by 240 sheet. The landmarks every part is drawn against:
//!
//! - skull: x 72 to 167, top at y 48, the same in every face shape
//! - near ear: around (70, 114); the far ear is hidden by the turn
//! - brow line y 95; eyes at (107, 113) and (147, 113)
//! - nose ends above y 137; the mouth is centred on (128, 151)
//! - chin: y 168 to 180; collar: y 192
//!
//! Keep heads, hats and hair within 115 of the centre: the app crops to a circle.
//! Keep hair in front of the face above y 97 and it clears brows and glasses.

pub mod beards;
pub mod extras;
pub mod eyes;
pub mod faces;
pub mod garments;
pub mod glasses;
pub mod hair;
pub mod headwear;
pub mod mouths;
pub mod noses;
