//! Stereo XM playback for the bundled April Fools track. Supports the linear
//! periods, forward loops and effect columns used by this module.
const RATE: f64 = 44100.;
type Slot = [u8; 5];

fn word(data: &[u8], offset: usize) -> Option<usize> {
    Some(u16::from_le_bytes(data.get(offset..offset + 2)?.try_into().ok()?) as usize)
}
fn size(data: &[u8], offset: usize) -> Option<usize> {
    Some(u32::from_le_bytes(data.get(offset..offset + 4)?.try_into().ok()?) as usize)
}
fn take<'a>(data: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
    let (a, b) = data.split_at_checked(length)?;
    *data = b;
    Some(a)
}
struct Envelope {
    points: Vec<(u16, f64)>,
    sustain: Option<u16>,
    cycle: Option<(u16, u16)>,
}
impl Envelope {
    fn parse(header: &[u8], pan: bool) -> Option<Self> {
        let kind = header[233 + pan as usize];
        let offset = 129 + 48 * pan as usize;
        let n = if kind & 1 != 0 {
            header[225 + pan as usize]
        } else {
            0
        };
        if n > 12 {
            return None;
        }
        let mut points = Vec::new();
        for i in 0..n as usize {
            let idx = offset + 4 * i;
            points.push((word(header, idx)? as u16, word(header, idx + 2)? as f64));
        }
        let tick = |i: usize| {
            points
                .get(header[227 + 3 * pan as usize + i] as usize)
                .map(|p| p.0)
        };
        let sustain = if kind & 2 != 0 { tick(0) } else { None };
        let cycle = if kind & 4 != 0 {
            tick(1).zip(tick(2))
        } else {
            None
        };
        Some(Self {
            points,
            sustain,
            cycle,
        })
    }
    fn advance(&self, pos: &mut u16, key: bool, default: f64) -> f64 {
        let Some(&(last, value)) = self.points.last() else {
            return default;
        };
        if key && let Some(hold) = self.sustain {
            if *pos < hold {
                *pos += 1
            }
        } else if let Some((start, end)) = self.cycle
            && *pos >= end
        {
            *pos = start
        } else if *pos < last {
            *pos += 1
        }
        for pair in self.points.windows(2) {
            let (x, a) = pair[0];
            let (y, b) = pair[1];
            if (x..=y).contains(pos) {
                if x == y {
                    return a;
                }
                return a + (b - a) * (f64::from(*pos - x) / f64::from(y - x));
            }
        }
        value
    }
}
struct Sample {
    volume: f64,
    pan: f64,
    tune: f64,
    data: Vec<f64>,
    cycle: Option<(usize, usize)>,
}
impl Sample {
    fn parse(header: &[u8], data: &mut &[u8]) -> Option<Self> {
        let bytes = take(data, size(header, 0)?)?;
        let width = if header[14] & 16 != 0 { 2 } else { 1 };
        let mut samples = Vec::with_capacity(bytes.len() / width);
        let mut old = 0i16;
        for b in bytes.chunks_exact(width) {
            let delta = if width == 2 {
                i16::from_le_bytes([b[0], b[1]])
            } else {
                i16::from(b[0] as i8) << 8
            };
            old = old.wrapping_add(delta);
            samples.push(f64::from(old) / 32768.);
        }
        let cycle = if header[14] & 3 == 1 {
            let start = size(header, 4)? / width;
            let length = size(header, 8)? / width;
            if length == 0 || start > samples.len() || length > samples.len() - start {
                return None;
            }
            Some((start, start + length))
        } else {
            None
        };
        Some(Self {
            data: samples,
            cycle,
            volume: header[12].into(),
            pan: header[15].into(),
            tune: f64::from(header[16] as i8) * 64. + f64::from(header[13] as i8) / 2.,
        })
    }
}
struct Instrument {
    map: [u8; 96],
    samples: Vec<Sample>,
    volume: Envelope,
    pan: Envelope,
    fade: f64,
}
fn instruments(data: &mut &[u8], count: usize) -> Option<Vec<Option<Instrument>>> {
    let mut list = vec![None];
    for _ in 0..count {
        let header = take(data, size(data, 0)?)?;
        let n = word(header, 27)?;
        if n == 0 {
            list.push(None);
            continue;
        }
        let stride = size(header, 29)?;
        if header.len() < 241 || stride < 40 {
            return None;
        }
        let headers = take(data, n.checked_mul(stride)?)?;
        let samples = headers
            .chunks_exact(stride)
            .map(|h| Sample::parse(h, data))
            .collect::<Option<Vec<_>>>()?;
        list.push(Some(Instrument {
            map: header[33..129].try_into().ok()?,
            samples,
            volume: Envelope::parse(header, false)?,
            pan: Envelope::parse(header, true)?,
            fade: word(header, 239)? as f64,
        }));
    }
    Some(list)
}
fn pattern(data: &mut &[u8], channels: usize) -> Option<Vec<Slot>> {
    let header = take(data, size(data, 0)?)?;
    let rows = word(header, 5)?;
    if !(1..=256).contains(&rows) {
        return None;
    }
    let mut packed = take(data, word(header, 7)?)?;
    let mut notes = vec![[0; 5]; rows * channels];
    if !packed.is_empty() {
        for slot in &mut notes {
            let flags = *packed.first()?;
            if flags & 128 == 0 {
                slot.copy_from_slice(take(&mut packed, 5)?)
            } else {
                packed = &packed[1..];
                for (i, column) in slot.iter_mut().enumerate() {
                    if flags & (1 << i) != 0 {
                        *column = take(&mut packed, 1)?[0]
                    }
                }
            }
        }
    }
    Some(notes)
}

#[derive(Default, Clone)]
struct Channel {
    instrument: usize,
    sample: Option<(usize, usize)>,
    pos: f64,
    step: f64,
    period: f64,
    target: f64,
    volume: f64,
    pan: f64,
    gain: f64,
    left: f64,
    right: f64,
    volume_tick: u16,
    pan_tick: u16,
    fade: f64,
    key: bool,
    slide: f64,
    porta: f64,
    vibrato: u8,
    depth: u8,
    speed: u8,
}
impl Channel {
    fn row(&mut self, [note, id, volume, effect, param]: Slot, bank: &[Option<Instrument>]) {
        if id != 0
            && let Some(Some(inst)) = bank.get(id as usize)
        {
            self.instrument = id as usize;
            self.volume = inst.samples[0].volume;
            self.pan = inst.samples[0].pan;
        }
        if (1..=96).contains(&note) {
            let idx = usize::from(note - 1);
            let inst = bank[self.instrument].as_ref();
            let sample = inst.and_then(|i| i.samples.get(i.map[idx] as usize));
            let period = 7680. - idx as f64 * 64. - sample.map_or(0., |s| s.tune);
            if effect == 3 {
                self.target = period
            }
            if effect != 3 || self.sample.is_none() {
                self.period = period;
                self.pos = 0.;
                self.sample = inst.map(|i| (self.instrument, i.map[idx] as usize));
                if effect != 3 {
                    if let Some(s) = sample {
                        self.volume = s.volume
                    }
                    self.key = true;
                    self.volume_tick = 0;
                    self.pan_tick = 0;
                    self.fade = 65536.;
                    if effect != 4 {
                        self.vibrato = 0
                    }
                }
            }
        } else if note == 97 {
            self.key = false
        }
        match volume {
            0x10..=0x50 => self.volume = f64::from(volume - 16),
            0x80..=0x8f => self.volume = (self.volume - f64::from(volume & 15)).max(0.),
            0x90..=0x9f => self.volume = (self.volume + f64::from(volume & 15)).min(64.),
            0xc0..=0xcf => self.pan = f64::from(volume & 15) * 17.,
            _ => {}
        }
        match effect {
            1 | 2 if param != 0 => self.slide = f64::from(param) * 4.,
            3 if param != 0 => self.porta = f64::from(param) * 4.,
            4 => {
                if param & 15 != 0 {
                    self.depth = param & 15
                }
                if param >> 4 != 0 {
                    self.speed = param >> 4
                }
            }
            12 => self.volume = f64::from(param.min(64)),
            _ => {}
        }
    }
    fn tick(&mut self, slot: Slot, tick: usize, bank: &[Option<Instrument>]) {
        let [_, _, _, effect, param] = slot;
        if tick == 0 {
            self.row(slot, bank)
        } else {
            match effect {
                1 => self.period = (self.period - self.slide).max(1.),
                2 => self.period += self.slide,
                3 if self.target != 0. => {
                    self.period += (self.target - self.period).clamp(-self.porta, self.porta)
                }
                4 => self.vibrato = (self.vibrato + self.speed) & 63,
                10 => self.volume = (self.volume - f64::from(param & 15)).max(0.),
                14 if param >> 4 == 12 && tick == usize::from(param & 15) => self.volume = 0.,
                _ => {}
            }
        }
        let Some(inst) = &bank[self.instrument] else {
            return;
        };
        let vol = inst.volume.advance(&mut self.volume_tick, self.key, 64.);
        let pan = inst.pan.advance(&mut self.pan_tick, self.key, 32.);
        if !self.key {
            self.fade = (self.fade - inst.fade).max(0.)
        }
        let Some((ins, id)) = self.sample else { return };
        let sample = &bank[ins].as_ref().unwrap().samples[id];
        self.gain = self.volume / 64. * (sample.volume / 64.) * (vol / 64.) * (self.fade / 65536.);
        let p = (self.pan + (pan - 32.) * (128. - (self.pan - 128.).abs()) / 32.).clamp(0., 255.);
        self.left = ((255. - p) / 255.).sqrt();
        self.right = (p / 255.).sqrt();
        let mut period = self.period;
        if effect == 4 {
            let sine = (f64::from(self.vibrato & 31) * std::f64::consts::TAU / 64.).sin() as f32;
            period += f64::from(sine) * f64::from(self.depth) * 4.;
        } else if effect == 0 {
            let offset = match tick % 3 {
                1 => param >> 4,
                2 => param & 15,
                _ => 0,
            };
            period -= f64::from(offset) * 64.;
        }
        self.step = 8363. * ((4608. - period) / 768.).exp2() / RATE;
    }
    fn mix(&mut self, bank: &[Option<Instrument>], stereo: &mut [f64; 2]) {
        let Some((ins, id)) = self.sample else { return };
        if self.gain < 1. / 256. {
            return;
        }
        let s = &bank[ins].as_ref().unwrap().samples[id];
        let index = self.pos.floor() as usize;
        let Some(&a) = s.data.get(index) else { return };
        let b = s
            .data
            .get(index + 1)
            .copied()
            .unwrap_or_else(|| s.cycle.map_or(a, |(start, _)| s.data[start]));
        let value = (a + (b - a) * self.pos.fract()) * self.gain;
        stereo[0] += value * self.left * 0.25;
        stereo[1] += value * self.right * 0.25;
        self.pos += self.step;
        if let Some((start, end)) = s.cycle {
            if self.pos >= end as f64 {
                self.pos = start as f64 + (self.pos - end as f64) % (end - start) as f64
            }
        } else if self.pos >= s.data.len() as f64 {
            self.sample = None
        }
    }
}

pub struct Player {
    bank: Vec<Option<Instrument>>,
    patterns: Vec<Vec<Slot>>,
    orders: Vec<u8>,
    channels: Vec<Channel>,
    order: usize,
    row: usize,
    next: Option<usize>,
    tick: usize,
    speed: usize,
    bpm: usize,
    remaining: usize,
}
impl Player {
    pub fn load(bytes: &[u8]) -> Option<Self> {
        if !bytes.starts_with(b"Extended Module: ") {
            return None;
        }
        let mut data = bytes.get(60usize.checked_add(size(bytes, 60)?)?..)?;
        let count = word(bytes, 68)?;
        let len = word(bytes, 64)?;
        let n = word(bytes, 70)?;
        if !(1..=32).contains(&count) || !(1..=256).contains(&len) || n > 256 {
            return None;
        }
        let orders = bytes.get(80..80 + len)?.to_vec();
        if orders.iter().any(|&v| v as usize >= n) {
            return None;
        }
        let patterns = (0..n)
            .map(|_| pattern(&mut data, count))
            .collect::<Option<Vec<_>>>()?;
        let bank = instruments(&mut data, word(bytes, 72)?)?;
        for i in bank.iter().flatten() {
            if i.map.iter().any(|&v| v as usize >= i.samples.len()) {
                return None;
            }
        }
        Some(Self {
            bank,
            patterns,
            orders,
            channels: vec![Channel::default(); count],
            speed: word(bytes, 76)?,
            bpm: word(bytes, 78)?,
            order: 0,
            row: 0,
            next: None,
            tick: 0,
            remaining: 0,
        })
    }
    fn advance(&mut self) {
        let pattern = &self.patterns[self.orders[self.order] as usize];
        let start = self.row * self.channels.len();
        for (channel, &slot) in self.channels.iter_mut().zip(&pattern[start..]) {
            if self.tick == 0 {
                let p = slot[4] as usize;
                match slot[3] {
                    11 => self.next = Some(p),
                    15 if p < 32 => self.speed = p,
                    15 => self.bpm = p,
                    _ => {}
                }
            }
            channel.tick(slot, self.tick, &self.bank);
        }
        self.tick += 1;
        if self.tick >= self.speed {
            self.tick = 0;
            self.row += 1;
            if let Some(next) = self.next.take() {
                self.order = next;
                self.row = 0
            } else if self.row * self.channels.len() >= pattern.len() {
                self.row = 0;
                self.order += 1
            }
            if self.order >= self.orders.len() {
                self.order = 0;
                self.channels.fill(Channel::default())
            }
        }
        self.remaining = (RATE * 2.5 / self.bpm.max(1) as f64).ceil() as usize;
    }
    pub fn mix(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right) {
            if self.remaining == 0 {
                self.advance()
            }
            self.remaining -= 1;
            let mut stereo = [0.; 2];
            for c in &mut self.channels {
                c.mix(&self.bank, &mut stereo)
            }
            *l = stereo[0] as f32;
            *r = stereo[1] as f32;
        }
    }
}
