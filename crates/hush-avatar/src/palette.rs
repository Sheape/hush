//! Colour. A portrait has one background, one skin, one hair colour and three
//! cloth colours chosen to sit together.

pub type Rgb = [u8; 3];

const fn hex(rgb: u32) -> Rgb {
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

const INK: Rgb = hex(0x1E1A19);
const PAPER: Rgb = hex(0xFDFAF3);

/// What a mark is made of; the palette decides the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// One fixed colour, for drawings that never vary.
    Paint(u32),
    Ink,
    /// Eye whites and teeth.
    Paper,
    Skin,
    /// Skin in shadow: under the chin, inside the ear.
    Shade,
    Blush,
    Lip,
    /// Light on a bare head.
    Shine,
    /// An unshaven jaw.
    Stubble,
    /// Clipped hair, the scalp showing through.
    Buzz,
    Hair,
    /// Loose strokes that show how hair falls.
    Strand,
    /// The line between two tresses.
    Crease,
    /// Undyed cloth: shirts beneath things.
    Linen,
    /// Main garment.
    Cloth,
    /// Hats, scarves and patterns.
    Accent,
    /// Small touches: ties, bands, earrings.
    Trim,
    /// Clear glass in front of skin.
    Lens,
    /// Dark glass.
    Glass,
}

pub struct Skin {
    base: Rgb,
    shade: Rgb,
    blush: Rgb,
    lip: Rgb,
    /// 0 lightest to 7 deepest.
    pub depth: u8,
}

const fn skin(depth: u8, base: u32, shade: u32, blush: u32, lip: u32) -> Skin {
    Skin {
        base: hex(base),
        shade: hex(shade),
        blush: hex(blush),
        lip: hex(lip),
        depth,
    }
}

pub static SKINS: [Skin; 8] = [
    skin(0, 0xFFE9DC, 0xF3CDBB, 0xF7B9AC, 0xD9685F),
    skin(1, 0xFBDCC4, 0xECBD9F, 0xF2A993, 0xCF5F55),
    skin(2, 0xF3C9A5, 0xDEA67E, 0xE8957A, 0xC2544A),
    skin(3, 0xE4AF84, 0xCB8E62, 0xD87F60, 0xB04A3F),
    skin(4, 0xCD9063, 0xB07147, 0xC26A4A, 0x98392F),
    skin(5, 0xB07449, 0x925A34, 0xA8553A, 0x7E2D27),
    skin(6, 0x935C3A, 0x774527, 0x8F4530, 0xC56A5C),
    skin(7, 0x7C4B31, 0x623722, 0x7F3D2C, 0xBC6455),
];

pub struct HairColour {
    base: Rgb,
    strand: Rgb,
    crease: Rgb,
    /// Weight on light, medium and deep skin.
    pub weights: [u32; 3],
}

const fn hair(base: u32, strand: u32, crease: u32, weights: [u32; 3]) -> HairColour {
    HairColour {
        base: hex(base),
        strand: hex(strand),
        crease: hex(crease),
        weights,
    }
}

pub static HAIR_COLOURS: [HairColour; 9] = [
    // Ink itself, the default of the whole style.
    hair(0x1E1A19, 0x746A66, 0x8A7F7A, [34, 52, 62]),
    hair(0x4B3027, 0x8B6250, 0x1E1A19, [14, 18, 14]),
    hair(0x8D5234, 0x1E1A19, 0x1E1A19, [13, 10, 4]),
    hair(0xD9763C, 0x1E1A19, 0x1E1A19, [13, 3, 0]),
    hair(0xEBC073, 0x1E1A19, 0x1E1A19, [13, 3, 3]),
    hair(0xB9B4AE, 0x1E1A19, 0x1E1A19, [6, 6, 7]),
    hair(0xFAF6EE, 0x1E1A19, 0x1E1A19, [6, 5, 6]),
    // Dyed.
    hair(0xE9A0AA, 0x1E1A19, 0x1E1A19, [4, 3, 3]),
    hair(0x5F9C9A, 0x1E1A19, 0x1E1A19, [3, 3, 3]),
];

pub struct Scheme {
    pub background: Rgb,
    cloth: Rgb,
    accent: Rgb,
    trim: Rgb,
    /// Whether pale skin stands clear of the background.
    pub suits_pale: bool,
}

const fn scheme(background: u32, cloth: u32, accent: u32, trim: u32, suits_pale: bool) -> Scheme {
    Scheme {
        background: hex(background),
        cloth: hex(cloth),
        accent: hex(accent),
        trim: hex(trim),
        suits_pale,
    }
}

// Cloth meets the page at the foot of the picture, so none of it is as light as
// a white page or as dark as Catppuccin Mocha's base.
const CREAM: u32 = 0xF4EADA;
const SLATE: u32 = 0x5F6280;
const CLAY: u32 = 0xE07258;
const MUSTARD: u32 = 0xEDB75A;
const PINE: u32 = 0x4F8A7B;
const DENIM: u32 = 0x5C82BC;
const ROSE: u32 = 0xEC9AA8;
const PLUM: u32 = 0x8C689C;
const SKY: u32 = 0xA5CBE6;

/// Catppuccin Mocha's fourteen accents, the strongest softened towards rosewater,
/// each with two outfits chosen for it.
pub static SCHEMES: [Scheme; 28] = [
    // Rosewater
    scheme(0xF5E0DC, CLAY, DENIM, MUSTARD, false),
    scheme(0xF5E0DC, PINE, CREAM, CLAY, false),
    // Flamingo
    scheme(0xF2CDCD, DENIM, CREAM, MUSTARD, false),
    scheme(0xF2CDCD, CREAM, PLUM, PINE, false),
    // Pink
    scheme(0xF5C8E6, PLUM, MUSTARD, CREAM, true),
    scheme(0xF5C8E6, CREAM, PINE, CLAY, true),
    // Mauve
    scheme(0xD3B6F5, MUSTARD, PLUM, CREAM, true),
    scheme(0xD3B6F5, CREAM, CLAY, DENIM, true),
    // Red
    scheme(0xF3A3B8, CREAM, SLATE, CLAY, true),
    scheme(0xF3A3B8, SLATE, CREAM, MUSTARD, true),
    // Maroon
    scheme(0xEDB0B8, PINE, MUSTARD, CREAM, true),
    scheme(0xEDB0B8, SKY, CLAY, CREAM, true),
    // Peach
    scheme(0xF9C09B, DENIM, CREAM, CLAY, false),
    scheme(0xF9C09B, CREAM, PINE, MUSTARD, false),
    // Yellow
    scheme(0xF9E2AF, CLAY, DENIM, CREAM, true),
    scheme(0xF9E2AF, PINE, CLAY, CREAM, true),
    // Green
    scheme(0xB6E3AF, CREAM, CLAY, MUSTARD, true),
    scheme(0xB6E3AF, PLUM, CREAM, MUSTARD, true),
    // Teal
    scheme(0xA2E2D7, ROSE, CREAM, CLAY, true),
    scheme(0xA2E2D7, CREAM, MUSTARD, CLAY, true),
    // Sky
    scheme(0x9ADEEA, CLAY, CREAM, MUSTARD, true),
    scheme(0x9ADEEA, MUSTARD, SLATE, CREAM, true),
    // Sapphire
    scheme(0x8ECDEB, CREAM, ROSE, PINE, true),
    scheme(0x8ECDEB, SLATE, MUSTARD, CLAY, true),
    // Blue
    scheme(0xA0C0F7, CREAM, DENIM, CLAY, true),
    scheme(0xA0C0F7, MUSTARD, CLAY, CREAM, true),
    // Lavender
    scheme(0xBFC7FB, CLAY, MUSTARD, CREAM, true),
    scheme(0xBFC7FB, CREAM, PLUM, MUSTARD, true),
];

pub struct Palette {
    pub skin: &'static Skin,
    pub hair: &'static HairColour,
    pub scheme: &'static Scheme,
}

/// For drawings that bring their own colours.
pub static EASEL: Palette = Palette {
    skin: &SKINS[0],
    hair: &HAIR_COLOURS[0],
    scheme: &SCHEMES[0],
};

impl Palette {
    fn rgb(&self, tone: Tone) -> Rgb {
        match tone {
            Tone::Paint(rgb) => hex(rgb),
            Tone::Ink => INK,
            Tone::Paper => PAPER,
            Tone::Skin => self.skin.base,
            Tone::Shade => self.skin.shade,
            Tone::Blush => self.skin.blush,
            Tone::Lip => self.skin.lip,
            Tone::Shine => blend(self.skin.base, PAPER, 60),
            Tone::Stubble => blend(self.skin.base, self.hair.base, 20),
            Tone::Buzz => blend(self.skin.base, self.hair.base, 42),
            Tone::Hair => self.hair.base,
            Tone::Strand => self.hair.strand,
            Tone::Crease => self.hair.crease,
            Tone::Linen => hex(CREAM),
            Tone::Cloth => self.scheme.cloth,
            Tone::Accent => self.scheme.accent,
            Tone::Trim => self.scheme.trim,
            Tone::Lens => blend(self.skin.base, PAPER, 34),
            Tone::Glass => hex(0x3C4650),
        }
    }

    pub fn get(&self, tone: Tone) -> String {
        css(self.rgb(tone))
    }
}

pub fn css([r, g, b]: Rgb) -> String {
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// `a` with `percent` of `b` in it.
fn blend(a: Rgb, b: Rgb, percent: u16) -> Rgb {
    std::array::from_fn(|i| {
        ((u16::from(a[i]) * (100 - percent) + u16::from(b[i]) * percent) / 100) as u8
    })
}
