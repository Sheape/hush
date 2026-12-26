//! Choosing a character from a seed, and drawing it.

use crate::{
    curve::v,
    palette::{HAIR_COLOURS, Palette, SCHEMES, SKINS},
    parts::{
        beards::{BEARDS, Beard},
        extras::{EARRINGS, Extra, HEADPHONES, SKIN_MARKS},
        eyes::{BROWS, Brows, EYES, Eyes},
        faces::{EAR, FACES, Face, NECK},
        garments::{GARMENTS, Garment},
        glasses::{GLASSES, Glasses},
        hair::{HAIR, Hair, TUCKED},
        headwear::{HEADWEAR, Headwear},
        mouths::{MOUTHS, Mouth},
        noses::{NOSES, Nose},
    },
    pen::{Mark, Pen},
    rng::{Rng, Stream},
};

pub struct Portrait {
    seed: u64,
    palette: Palette,
    face: &'static Face,
    hair: Option<&'static Hair>,
    headwear: Option<&'static Headwear>,
    eyes: Option<&'static Eyes>,
    brows: Option<&'static Brows>,
    nose: &'static Nose,
    mouth: &'static Mouth,
    beard: Option<&'static Beard>,
    glasses: Option<&'static Glasses>,
    skin_mark: &'static Extra,
    earring: Option<&'static Extra>,
    headphones: bool,
    garment: &'static Garment,
    facing_left: bool,
    /// Tenths of a degree.
    tilt: i32,
}

/// `weight` if the part is allowed here, otherwise never.
fn when(allowed: bool, weight: u32) -> u32 {
    if allowed { weight } else { 0 }
}

impl Portrait {
    /// Every rule about what goes with what lives here. Later features give way
    /// to earlier ones.
    pub fn new(seed: u64) -> Self {
        let rng = |stream| Rng::new(seed, stream);

        let skin = rng(Stream::Skin).pick(&SKINS, |_| 1);
        let scheme =
            rng(Stream::Scheme).pick(&SCHEMES, |s| when(s.suits_pale || skin.depth > 2, 1));
        let band = match skin.depth {
            0..=2 => 0,
            3..=4 => 1,
            _ => 2,
        };
        let hair_colour = rng(Stream::HairColour).pick(&HAIR_COLOURS, |h| h.weights[band]);
        let face = rng(Stream::Face).pick(FACES, |f| f.weight);

        let mut top = rng(Stream::Top);
        let headwear = top.chance(24).then(|| top.pick(HEADWEAR, |h| h.weight));
        let hair = match headwear {
            None => Some(top.pick(HAIR, |h| h.weight)),
            Some(hat) if hat.hair => Some(rng(Stream::Tucked).pick(TUCKED, |h| h.weight)),
            Some(_) => None,
        };
        let ear = headwear.is_none_or(|h| h.ear) && hair.is_none_or(|h| h.ear);

        let mut beard = rng(Stream::Beard);
        let bearded = headwear.is_none_or(|h| h.beard) && hair.is_none_or(|h| h.beard);
        let beard = (bearded && beard.chance(45)).then(|| beard.pick(BEARDS, |b| b.weight));

        let mut glasses = rng(Stream::Glasses);
        let glasses = glasses
            .chance(30)
            .then(|| glasses.pick(GLASSES, |g| g.weight));

        let eyes = (!glasses.is_some_and(|g| g.opaque)).then(|| {
            rng(Stream::Eyes).pick(EYES, |e| {
                when(
                    (e.whites || skin.depth < 6) && !(e.ornate && glasses.is_some()),
                    e.weight,
                )
            })
        });
        let brows =
            (!hair.is_some_and(|h| h.fringe)).then(|| rng(Stream::Brows).pick(BROWS, |b| b.weight));
        let mouth = rng(Stream::Mouth).pick(MOUTHS, |m| when(m.small || beard.is_none(), m.weight));

        let mut extra = rng(Stream::Earring);
        let headphones = headwear.is_none() && hair.is_some_and(|h| h.close) && extra.chance(18);
        let earring = (ear && !headphones).then(|| {
            let clear = hair.is_none_or(|h| h.nape_clear);
            extra.pick(EARRINGS, |e| when(clear || !e.dangles, e.weight))
        });

        let collar_hidden =
            headwear.is_some_and(|h| !h.mid.is_empty()) || beard.is_some_and(|b| b.long);
        let mut pose = rng(Stream::Pose);

        Self {
            seed,
            palette: Palette {
                skin,
                hair: hair_colour,
                scheme,
            },
            face,
            hair,
            headwear,
            eyes,
            brows,
            nose: rng(Stream::Nose).pick(NOSES, |n| when(n.low || glasses.is_none(), n.weight)),
            mouth,
            beard,
            glasses,
            skin_mark: rng(Stream::Mark).pick(SKIN_MARKS, |m| {
                when(
                    (!m.on_cheek || beard.is_none()) && (!m.near_ear || ear),
                    m.weight,
                )
            }),
            earring,
            headphones,
            garment: rng(Stream::Garment)
                .pick(GARMENTS, |g| when(g.plain || !collar_hidden, g.weight)),
            facing_left: pose.chance(50),
            tilt: (pose.signed() * 45.0) as i32,
        }
    }

    pub fn background(&self) -> [u8; 3] {
        self.palette.scheme.background
    }

    pub fn svg(&self) -> String {
        let mut pen = Pen::new(self.seed, &self.palette, Rng::new(self.seed, Stream::Hand));
        pen.begin(self.background());
        pen.out.push_str(if self.facing_left {
            r#"<g transform="translate(2400) scale(-1 1)">"#
        } else {
            "<g>"
        });

        let head = format!(
            r#"<g transform="rotate({}.{} 1200 1750)">"#,
            self.tilt / 10,
            (self.tilt % 10).abs()
        );
        let hair = |layer: fn(&Hair) -> &'static [Mark]| self.hair.map_or(&[][..], layer);
        let hat = |layer: fn(&Headwear) -> &'static [Mark]| self.headwear.map_or(&[][..], layer);

        pen.out.push_str(&head);
        pen.draw(hair(|h| h.back));
        pen.out.push_str("</g>");
        pen.draw(self.garment.back);
        pen.draw(NECK);
        pen.draw(self.garment.marks);
        pen.out.push_str(&head);
        pen.draw(hair(|h| h.mid));
        pen.draw(hat(|h| h.mid));
        self.head(&mut pen);
        pen.draw(hair(|h| h.front));
        pen.draw(hat(|h| h.front));
        if self.headphones {
            pen.draw(HEADPHONES);
        }
        if let Some(earring) = self.earring {
            pen.draw(earring.marks);
        }
        pen.out.push_str("</g></g>");
        pen.finish()
    }

    fn head(&self, pen: &mut Pen) {
        pen.draw(self.face.head);
        if self.earring.is_some() {
            pen.draw(EAR);
        }
        pen.draw(self.skin_mark.marks);
        if let Some(beard) = self.beard {
            if beard.on_skin {
                pen.draw_inside(self.face.outline, beard.marks);
            } else {
                pen.draw(beard.marks);
            }
        }
        pen.draw(self.mouth.marks);
        pen.draw(self.nose.marks);
        if let Some(glasses) = self.glasses {
            pen.draw(glasses.lenses);
        }
        let (near, far) = (v(107.0, 113.0), v(147.0, 113.0));
        if let Some(eyes) = self.eyes {
            pen.draw_at(eyes.near, near, false);
            pen.draw_at(eyes.far.unwrap_or(eyes.near), far, eyes.mirror);
        }
        if let Some(brows) = self.brows {
            // Lifted clear of a frame.
            let up = v(0.0, if self.glasses.is_some() { -23.0 } else { -21.0 });
            pen.draw_at(brows.near, near + up, false);
            pen.draw_at(brows.far, far + up, false);
        }
        if let Some(glasses) = self.glasses {
            pen.draw(glasses.marks);
        }
    }
}
