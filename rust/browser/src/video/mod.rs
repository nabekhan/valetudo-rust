//! Duststreamer sends MPEG-1 video in 188-byte transport packets. Decode the
//! I/P subset used by the original software player. See THIRD_PARTY.md.
mod tables;
use tables::*;

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: &[u8] = include_bytes!("../../tests/camera.mpegts");
    #[test]
    fn jsmpeg_frame_parity() {
        let expected: Vec<u32> =
            serde_json::from_str(include_str!("../../tests/camera-hashes.json")).unwrap();
        for chunk in [1, 187, 188, 359, 65536] {
            let mut decoder = Stream::default();
            let mut actual = vec![];
            for bytes in VIDEO.chunks(chunk) {
                decoder.push(bytes, |frame| {
                    assert_eq!((frame.width, frame.height), (96, 64));
                    let mut rgba = Vec::new();
                    frame.write_rgba(&mut rgba);
                    let hash = rgba.iter().fold(2166136261u32, |h, b| {
                        (h ^ u32::from(*b)).wrapping_mul(16777619)
                    });
                    actual.push(hash);
                });
            }
            assert_eq!(actual, expected, "chunk size {chunk}");
        }
    }
    #[test]
    fn bad_packets_and_midstream_start() {
        let mut decoder = Stream::default();
        decoder.push(&[0x47; 376], |_| panic!("invalid frame"));
        let mut frames = 0;
        decoder.push(&VIDEO[793..], |_| frames += 1);
        assert!(frames > 0 && frames < 12);
        for cut in (0..VIDEO.len()).step_by(137) {
            let mut decoder = Stream::default();
            let mut bytes = VIDEO[..cut].to_vec();
            for b in bytes.iter_mut().rev().take(78) {
                *b = 0xff
            }
            decoder.push(&bytes, |_| {});
        }
    }
}

#[derive(Default)]
pub struct Stream {
    buffer: Vec<u8>,
    pid: Option<u16>,
    pes: Vec<u8>,
    decoder: Decoder,
}

impl Stream {
    pub fn push(&mut self, bytes: &[u8], mut render: impl FnMut(&Frame)) {
        self.buffer.extend_from_slice(bytes);
        let mut rest = self.buffer.as_slice();
        while rest.len() >= 188 {
            if rest[0] != 0x47 {
                rest = &rest[1..];
                continue;
            }
            let (packet, next) = rest.split_at(188);
            rest = next;
            if packet[1] & 0x80 != 0 || packet[3] & 0x10 == 0 {
                continue;
            }
            let pid = u16::from_be_bytes([packet[1] & 31, packet[2]]);
            let start = packet[1] & 0x40 != 0;
            let padded = packet[3] & 0x20 != 0;
            let offset = if padded {
                5 + usize::from(packet[4])
            } else {
                4
            };
            let Some(mut payload) = packet.get(offset..) else {
                continue;
            };
            if start {
                if !payload.starts_with(&[0, 0, 1, 0xe0]) || payload.len() < 9 {
                    continue;
                }
                let Some(video) = payload.get(9 + usize::from(payload[8])..) else {
                    continue;
                };
                self.pid = Some(pid);
                payload = video;
                self.decoder.consume(&self.pes, &mut render);
                self.pes.clear();
            }
            if self.pid != Some(pid) {
                continue;
            }
            if self.pes.len() + payload.len() > 2 * 1024 * 1024 {
                self.pes.clear();
                self.pid = None;
                continue;
            }
            self.pes.extend_from_slice(payload);
            if padded && !start {
                self.decoder.consume(&self.pes, &mut render);
                self.pes.clear();
            }
        }
        self.buffer.drain(..self.buffer.len() - rest.len());
    }
}

struct Bits<'a> {
    bytes: &'a [u8],
    pos: usize,
}
impl Bits<'_> {
    fn read(&mut self, n: usize) -> Option<i32> {
        let mut out = 0;
        for _ in 0..n {
            let bit = (self.bytes.get(self.pos / 8)? >> (7 - self.pos % 8)) & 1;
            self.pos += 1;
            out = (out << 1) | i32::from(bit);
        }
        Some(out)
    }
    fn vlc(&mut self, table: &[i32]) -> Option<i32> {
        let mut node = 0;
        loop {
            node = usize::try_from(*table.get(node + self.read(1)? as usize)?).ok()?;
            if table[node] == 0 {
                return Some(table[node + 2]);
            }
        }
    }
}

impl Default for Decoder {
    fn default() -> Self {
        Self {
            frame: Frame::default(),
            previous: Frame::default(),
            matrices: [DEFAULT_INTRA_QUANT_MATRIX, [16; 64]],
        }
    }
}
struct Decoder {
    frame: Frame,
    previous: Frame,
    matrices: [[i32; 64]; 2],
}
#[derive(Default)]
pub struct Frame {
    pub width: usize,
    pub height: usize,
    cols: usize,
    planes: [Vec<u8>; 3],
}
impl Frame {
    fn new(width: usize, height: usize) -> Self {
        let cols = width.div_ceil(16);
        let size = cols * height.div_ceil(16) * 256;
        Self {
            width,
            height,
            cols,
            planes: [vec![0; size], vec![0; size / 4], vec![0; size / 4]],
        }
    }
    pub fn write_rgba(&self, rgba: &mut Vec<u8>) {
        rgba.clear();
        rgba.reserve(self.width * self.height * 4);
        let stride = self.cols * 16;
        let [y, cb, cr] = &self.planes;
        for row in 0..self.height {
            for col in 0..self.width {
                let chroma = (row / 2) * (stride / 2) + col / 2;
                let l = i32::from(y[row * stride + col]);
                let u = i32::from(cb[chroma]);
                let v = i32::from(cr[chroma]);
                let r = v + ((v * 103) >> 8) - 179;
                let g = ((u * 88) >> 8) - 44 + ((v * 183) >> 8) - 91;
                let b = u + ((u * 198) >> 8) - 227;
                rgba.extend_from_slice(&[clip(l + r), clip(l - g), clip(l + b), 255]);
            }
        }
    }

    fn predict(&mut self, prev: &Self, address: usize, motion: [i32; 2]) -> Option<()> {
        for (plane, (dst, src)) in self.planes.iter_mut().zip(&prev.planes).enumerate() {
            let divisor = if plane == 0 { 1 } else { 2 };
            let size = 16 / divisor as usize;
            let stride = self.cols * size;
            let dest = (address / self.cols * stride + address % self.cols) * size;
            let [x, y] = motion.map(|v| v / divisor);
            let source =
                dest.checked_add_signed((y >> 1) as isize * stride as isize + (x >> 1) as isize)?;
            let dx = (x & 1) as usize;
            let dy = (y & 1) as usize * stride;
            for row in 0..size {
                let pos = source + row * stride;
                let out = &mut dst[dest + row * stride..][..size];
                let a = src.get(pos..pos + size + dx)?;
                if dx == 0 && dy == 0 {
                    out.copy_from_slice(a);
                    continue;
                }
                let b = src.get(pos + dy..pos + dy + size + dx)?;
                for (i, value) in out.iter_mut().enumerate() {
                    *value = ((u16::from(a[i])
                        + u16::from(a[i + dx])
                        + u16::from(b[i])
                        + u16::from(b[i + dx])
                        + 2)
                        >> 2) as u8;
                }
            }
        }
        Some(())
    }

    fn store(&mut self, address: usize, block: usize, intra: bool, coeff: &[i32; 64]) {
        let plane = block.saturating_sub(3);
        let size = if plane == 0 { 16 } else { 8 };
        let stride = self.cols * size;
        let mut start = (address / self.cols * stride + address % self.cols) * size;
        if plane == 0 {
            start += (block % 2 + block / 2 * stride) * 8
        }
        for (row, values) in coeff.as_chunks::<8>().0.iter().enumerate() {
            let pixels = &mut self.planes[plane][start + row * stride..][..8];
            for (pixel, &v) in pixels.iter_mut().zip(values) {
                *pixel = clip(v + if intra { 0 } else { i32::from(*pixel) });
            }
        }
    }
}

fn clip(value: i32) -> u8 {
    value.clamp(0, 255) as u8
}

#[derive(Clone, Copy)]
struct Picture {
    predictive: bool,
    full_pel: bool,
    r_size: usize,
}
impl Picture {
    fn read(bits: &mut Bits) -> Option<Self> {
        bits.pos += 10;
        let kind = bits.read(3)?;
        bits.pos += 16;
        match kind {
            1 => Some(Self {
                predictive: false,
                full_pel: false,
                r_size: 0,
            }),
            2 => Some(Self {
                predictive: true,
                full_pel: bits.read(1)? != 0,
                r_size: (bits.read(3)? as usize).checked_sub(1)?,
            }),
            _ => None,
        }
    }
    fn motion(self, bits: &mut Bits, prev: &mut [i32; 2]) -> Option<[i32; 2]> {
        let limit = 16 << self.r_size;
        for v in prev.iter_mut() {
            let code = bits.vlc(&MOTION)?;
            if code != 0 {
                let magnitude = ((code.abs() - 1) << self.r_size) + bits.read(self.r_size)? + 1;
                *v = (*v + code.signum() * magnitude + limit).rem_euclid(limit * 2) - limit;
            }
        }
        Some(prev.map(|v| if self.full_pel { 2 * v } else { v }))
    }
}

impl Decoder {
    fn consume(&mut self, bytes: &[u8], render: &mut impl FnMut(&Frame)) {
        let mut picture = None;
        let mut decoded = false;
        let mut starts = bytes
            .windows(3)
            .enumerate()
            .filter_map(|(i, w)| (w == [0, 0, 1]).then_some(i))
            .peekable();
        while let Some(i) = starts.next() {
            let end = starts.peek().copied().unwrap_or(bytes.len());
            let Some((&code, payload)) = bytes[i + 3..end].split_first() else {
                continue;
            };
            let mut bits = Bits {
                bytes: payload,
                pos: 0,
            };
            match code {
                0xb3 => {
                    if self.sequence(&mut bits).is_none() {
                        return;
                    }
                }
                0 => picture = Picture::read(&mut bits),
                1..=0xaf if self.frame.cols != 0 => {
                    if let Some(pic) = picture {
                        if self.slice(&mut bits, pic, usize::from(code) - 1).is_none() {
                            return;
                        }
                        decoded = true;
                    }
                }
                _ => {}
            }
        }
        if decoded {
            render(&self.frame);
            std::mem::swap(&mut self.frame, &mut self.previous);
        }
    }
    fn sequence(&mut self, bits: &mut Bits) -> Option<()> {
        let width = bits.read(12)? as usize;
        let height = bits.read(12)? as usize;
        if width == 0 || height == 0 || width * height > 4_194_304 {
            return None;
        }
        bits.pos += 38;
        let mut matrices = [DEFAULT_INTRA_QUANT_MATRIX, [16; 64]];
        for matrix in &mut matrices {
            if bits.read(1)? != 0 {
                for index in ZIG_ZAG {
                    matrix[index] = bits.read(8)?
                }
            }
        }
        self.matrices = matrices;
        if (width, height) != (self.frame.width, self.frame.height) {
            self.frame = Frame::new(width, height);
            self.previous = Frame::new(width, height);
        }
        Some(())
    }
    fn slice(&mut self, bits: &mut Bits, pic: Picture, row: usize) -> Option<()> {
        let mut scale = bits.read(5)?;
        while bits.read(1)? != 0 {
            bits.read(8)?;
        }
        let mut predictors = [128; 3];
        let mut motion = [0; 2];
        let mut next = row * self.frame.cols;
        let mut first = true;
        let count = self.frame.planes[0].len() / 256;
        while bits.pos.div_ceil(8) < bits.bytes.len() {
            let mut skip = 0;
            loop {
                match bits.vlc(&MACROBLOCK_ADDRESS_INCREMENT)? {
                    34 => continue,
                    35 => skip += 33,
                    n => {
                        skip += n as usize - 1;
                        break;
                    }
                }
            }
            let address = next + skip;
            if address >= count {
                return None;
            }
            if !first && skip > 0 {
                predictors = [128; 3];
                motion = [0; 2];
                for block in next..address {
                    self.frame.predict(&self.previous, block, motion)?
                }
            }
            first = false;
            next = address + 1;
            let flags = bits.vlc(if pic.predictive {
                &MACROBLOCK_TYPE_PREDICTIVE
            } else {
                &MACROBLOCK_TYPE_INTRA
            })?;
            if flags & 16 != 0 {
                scale = bits.read(5)?
            }
            let intra = flags & 1 != 0;
            if intra {
                motion = [0; 2]
            } else {
                predictors = [128; 3];
                let prediction = if flags & 8 != 0 {
                    pic.motion(bits, &mut motion)?
                } else {
                    motion = [0; 2];
                    motion
                };
                self.frame.predict(&self.previous, address, prediction)?;
            }
            let mask = if flags & 2 != 0 {
                bits.vlc(&CODE_BLOCK_PATTERN)?
            } else if intra {
                63
            } else {
                0
            };
            for block in 0usize..6 {
                if mask & (32 >> block) != 0 {
                    let coeff = decode_block(
                        bits,
                        block,
                        intra,
                        &mut predictors,
                        scale,
                        &self.matrices[usize::from(!intra)],
                    )?;
                    self.frame.store(address, block, intra, &coeff);
                }
            }
        }
        Some(())
    }
}

fn decode_block(
    bits: &mut Bits,
    block: usize,
    intra: bool,
    predictors: &mut [i32; 3],
    scale: i32,
    matrix: &[i32; 64],
) -> Option<[i32; 64]> {
    let mut coeff = [0; 64];
    let mut n = 0;
    if intra {
        let dc = &mut predictors[block.saturating_sub(3)];
        let size = bits.vlc(if block < 4 {
            &DCT_DC_SIZE_LUMINANCE
        } else {
            &DCT_DC_SIZE_CHROMINANCE
        })? as usize;
        if size > 0 {
            let delta = bits.read(size)?;
            *dc += if delta & (1 << (size - 1)) != 0 {
                delta
            } else {
                delta + 1 - (1 << size)
            };
        }
        if !(-2048..=2047).contains(dc) {
            return None;
        }
        coeff[0] = *dc << 8;
        n = 1;
    }
    loop {
        let code = bits.vlc(&DCT_COEFF)?;
        if code == 1 && n > 0 && bits.read(1)? == 0 {
            break;
        }
        let mut level = if code == 0xffff {
            n += bits.read(6)? as usize;
            match bits.read(8)? {
                0 => bits.read(8)?,
                128 => bits.read(8)? - 256,
                x if x > 128 => x - 256,
                x => x,
            }
        } else {
            n += (code >> 8) as usize;
            let magnitude = code & 255;
            if bits.read(1)? != 0 {
                -magnitude
            } else {
                magnitude
            }
        };
        let index = *ZIG_ZAG.get(n)?;
        n += 1;
        level *= 2;
        if !intra {
            level += if level < 0 { -1 } else { 1 }
        }
        level = (level * scale * matrix[index]) >> 4;
        if level & 1 == 0 {
            level += if level > 0 { -1 } else { 1 }
        }
        coeff[index] = level.clamp(-2048, 2047) * PREMULTIPLIER_MATRIX[index];
    }
    if n == 1 {
        let dc = (coeff[0] + 128) >> 8;
        return Some([dc; 64]);
    }
    // Separable inverse DCT, fixed-point rounding as in MPEG1Video.IDCT.
    for col in 0..8 {
        let values = idct(std::array::from_fn(|i| coeff[i * 8 + col]));
        for (i, v) in values.into_iter().enumerate() {
            coeff[i * 8 + col] = v
        }
    }
    for row in coeff.as_chunks_mut::<8>().0 {
        let values = idct(*row);
        row.copy_from_slice(&values.map(|v| (v + 128) >> 8));
    }
    Some(coeff)
}

fn idct([m, a, b, c, d, e, f, g]: [i32; 8]) -> [i32; 8] {
    let b3 = b + f;
    let b4 = e - c;
    let b6 = a - g;
    let b7 = a + g + c + e;
    let x4 = ((b6 * 473 - b4 * 196 + 128) >> 8) - b7;
    let x0 = x4 - (((a + g - c - e) * 362 + 128) >> 8);
    let x2 = (((b - f) * 362 + 128) >> 8) - b3;
    let y3 = m - d + x2;
    let y4 = m + d + b3;
    let y5 = m - d - x2;
    let y6 = m + d - b3;
    let y7 = -x0 - ((b4 * 473 + b6 * 196 + 128) >> 8);
    [
        b7 + y4,
        x4 + y3,
        y5 - x0,
        y6 - y7,
        y6 + y7,
        x0 + y5,
        y3 - x4,
        y4 - b7,
    ]
}
