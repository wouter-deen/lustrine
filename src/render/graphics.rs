use std::collections::HashMap;

const MAX_STACK_DEPTH: usize = 64;
const MAX_OPERATOR_BYTES: usize = 1024;

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Ink(pub(crate) f32, pub(crate) f32, pub(crate) f32);

impl Ink {
    pub(crate) const BLACK: Self = Self(0., 0., 0.);

    /// Whether this ink is plain black (body text, not a colored link).
    pub(crate) fn is_black(self) -> bool {
        self == Self::BLACK
    }
}

// PDF numbers do not have exponents, NaNs, or infinities. Accept only the plain
// numeric/operator subset, never arbitrary PDF literal syntax.
fn number(token: &str) -> Option<f64> {
    let body = token.strip_prefix(['+', '-']).unwrap_or(token);
    let (mut digits, mut dots) = (0, 0);
    for c in body.bytes() {
        match c {
            b'0'..=b'9' => digits += 1,
            b'.' => dots += 1,
            _ => return None,
        }
    }
    (digits > 0 && dots <= 1)
        .then(|| token.parse::<f64>().ok().filter(|v| v.is_finite()))
        .flatten()
}

fn color_ops(data: &str, black_only: bool) -> Result<Option<Ink>, String> {
    const ERROR: &str = "Unsupported PDF color operation; the page needs PDF rendering.";
    if data.len() > MAX_OPERATOR_BYTES {
        return Err(ERROR.into());
    }
    let mut operands = [0.; 4];
    let mut n = 0;
    let mut ink = None;
    for token in operators(data) {
        if let Some(value) = number(token) {
            if n == operands.len() {
                return Err(ERROR.into());
            }
            operands[n] = value.clamp(0., 1.) as f32;
            n += 1;
            continue;
        }
        let [a, b, c, k] = operands;
        let value = match (token, n) {
            ("g" | "G", 1) => Ink(a, a, a),
            ("rg" | "RG", 3) => Ink(a, b, c),
            ("k" | "K", 4) => Ink(
                1. - (a + k).min(1.),
                1. - (b + k).min(1.),
                1. - (c + k).min(1.),
            ),
            _ => return Err(ERROR.into()),
        };
        if black_only && (value != Ink::BLACK || matches!(token, "k" | "K")) {
            return Err("rtex omitted a color-stack command for non-black ink; the page needs PDF rendering.".into());
        }
        // Glyphs and rules are fills. Stroke operators are valid but do not change them.
        if token.as_bytes()[0].is_ascii_lowercase() {
            ink = Some(value);
        }
        n = 0;
    }
    if n != 0 {
        return Err(ERROR.into());
    }
    Ok(ink)
}

fn operators(data: &str) -> impl Iterator<Item = &str> {
    data.split(['\0', '\t', '\n', '\x0c', '\r', ' '])
        .filter(|s| !s.is_empty())
}

#[derive(Clone, Copy)]
pub(super) struct Transform {
    pub(super) sx: f64,
    pub(super) sy: f64,
    pub(super) tx: f64,
    pub(super) ty: f64,
}

impl Transform {
    const IDENTITY: Self = Self {
        sx: 1.,
        sy: 1.,
        tx: 0.,
        ty: 0.,
    };

    pub(super) fn at(self, x: i32, y: i32) -> (f64, f64) {
        (
            self.sx * f64::from(x) + self.tx,
            self.sy * f64::from(y) + self.ty,
        )
    }

    fn scale_at(self, sx: f64, sy: f64, x: i32, y: i32) -> Option<Self> {
        // rtex reports the pivot in page space (y down), not the PDF's final e/f operands.
        let result = Self {
            sx: self.sx * sx,
            sy: self.sy * sy,
            tx: self.tx + self.sx * f64::from(x) * (1. - sx),
            ty: self.ty + self.sy * f64::from(y) * (1. - sy),
        };
        ((1. / 4096. ..=4096.).contains(&result.sx)
            && (1. / 4096. ..=4096.).contains(&result.sy)
            && result.tx.abs() <= f64::from(i32::MAX)
            && result.ty.abs() <= f64::from(i32::MAX))
        .then_some(result)
    }
}

struct Save {
    x: i32,
    y: i32,
    transform: Transform,
    ink: Ink,
}

pub(super) struct Graphics {
    pub(super) ink: Ink,
    pub(super) transform: Transform,
    saved: Vec<Save>,
    colors: HashMap<u16, Vec<Option<Ink>>>,
    // LuaHBTeX may produce null commands in v0.0.9. Only a wholly black,
    // default-stack stream is invariant to their missing push/pop/set semantics.
    ambiguous_colors: bool,
}

impl Default for Graphics {
    fn default() -> Self {
        Self {
            ink: Ink::BLACK,
            transform: Transform::IDENTITY,
            saved: Vec::new(),
            colors: HashMap::new(),
            ambiguous_colors: false,
        }
    }
}

impl Graphics {
    pub(super) fn scoped(&self) -> bool {
        !self.saved.is_empty()
    }

    pub(super) fn finish(&self) -> Result<(), String> {
        if self.scoped() || self.colors.values().any(|stack| stack.len() > 1) {
            return Err(
                "Unbalanced rtex graphics or color stack; the page needs PDF rendering.".into(),
            );
        }
        Ok(())
    }

    pub(super) fn color(&mut self, id: u16, cmd: Option<u8>, data: &str) -> Result<(), String> {
        if matches!(cmd, None | Some(255)) && id == 0 && self.colors.is_empty() {
            color_ops(data, true)?;
            self.ambiguous_colors = true;
            return Ok(());
        }
        if self.ambiguous_colors {
            return Err(
                "rtex mixed known and unknown color-stack commands; the page needs PDF rendering."
                    .into(),
            );
        }
        let stack = self.colors.entry(id).or_insert_with(|| {
            if id == 0 {
                vec![Some(Ink::BLACK)]
            } else {
                Vec::new()
            }
        });
        let ink = match cmd {
            Some(0) => {
                let ink = color_ops(data, false)?;
                if let Some(top) = stack.last_mut() {
                    *top = ink;
                } else {
                    stack.push(ink);
                }
                ink
            }
            Some(1) if !stack.is_empty() && stack.len() < MAX_STACK_DEPTH => {
                let ink = color_ops(data, false)?;
                stack.push(ink);
                ink
            }
            Some(2 | 3) if operators(data).next().is_none() => {
                if cmd == Some(2) && stack.len() > 1 {
                    stack.pop();
                } else if cmd == Some(2) || stack.is_empty() {
                    return Err("rtex color stack underflow or unknown initial color.".into());
                }
                stack.last().copied().flatten()
            }
            _ => {
                return Err(
                    "Unsupported rtex color-stack command; the page needs PDF rendering.".into(),
                );
            }
        };
        if let Some(ink) = ink {
            self.ink = ink;
        }
        Ok(())
    }

    pub(super) fn matrix(&mut self, op: &str, x: i32, y: i32, data: &str) -> Result<(), String> {
        const ERROR: &str = "Unsupported rtex matrix; only scoped positive axis-aligned scaling is rendered natively.";
        match op {
            "save" if data.is_empty() && self.saved.len() < MAX_STACK_DEPTH => {
                self.saved.push(Save {
                    x,
                    y,
                    transform: self.transform,
                    ink: self.ink,
                });
            }
            "restore" if data.is_empty() => {
                let save = self
                    .saved
                    .pop()
                    .filter(|s| (s.x, s.y) == (x, y))
                    .ok_or(ERROR)?;
                self.transform = save.transform;
                self.ink = save.ink;
            }
            "set" if self.scoped() && data.len() <= MAX_OPERATOR_BYTES => {
                let mut values = operators(data);
                let [Some(a), Some(0.), Some(0.), Some(d)] =
                    std::array::from_fn(|_| values.next().and_then(number))
                else {
                    return Err(ERROR.into());
                };
                if values.next().is_some() || a <= 0. || d <= 0. {
                    return Err(ERROR.into());
                }
                self.transform = self.transform.scale_at(a, d, x, y).ok_or(ERROR)?;
            }
            _ => return Err(ERROR.into()),
        }
        Ok(())
    }
}
