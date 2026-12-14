//! Web Audio synthesis using the pitch, amplitude and LPC data in Woodcock.tsx.
const PITCH: &[(f64, f32)] = &[
    (0.053, 183.93),
    (0.064, 184.99),
    (0.074, 184.99),
    (0.085, 186.06),
    (0.096, 186.06),
    (0.106, 186.06),
    (0.117, 184.99),
    (0.128, 184.99),
    (0.138, 183.93),
    (0.149, 183.93),
    (0.160, 183.93),
    (0.170, 183.93),
    (0.181, 182.87),
    (0.192, 182.87),
    (0.202, 181.81),
    (0.213, 180.77),
    (0.224, 180.77),
    (0.234, 179.73),
    (0.245, 179.73),
    (0.256, 174.61),
];
const AMP: &[(f64, f32)] = &[
    (0.000, 0.112),
    (0.010, 0.430),
    (0.021, 0.757),
    (0.032, 0.972),
    (0.042, 1.000),
    (0.053, 0.963),
    (0.064, 0.972),
    (0.074, 0.953),
    (0.085, 0.916),
    (0.096, 0.869),
    (0.106, 0.832),
    (0.117, 0.794),
    (0.128, 0.757),
    (0.138, 0.729),
    (0.149, 0.729),
    (0.160, 0.738),
    (0.170, 0.748),
    (0.181, 0.766),
    (0.192, 0.813),
    (0.202, 0.860),
    (0.213, 0.916),
    (0.224, 0.953),
    (0.234, 0.953),
    (0.245, 0.729),
    (0.256, 0.308),
    (0.266, 0.047),
    (0.277, 0.000),
];
use js_sys::{Float64Array, Math::random};
use wasm_bindgen::JsValue;
use web_sys::{AudioBuffer, AudioContext, BiquadFilterType, GainNode, OscillatorType};

struct Voice {
    context: AudioContext,
    mixer: GainNode,
    noise: AudioBuffer,
}
impl Drop for Voice {
    fn drop(&mut self) {
        let _ = self.context.close();
    }
}
impl Voice {
    fn new() -> Result<Self, JsValue> {
        let context = AudioContext::new()?;
        let mixer = context.create_gain()?;
        let coefficients = [
            1.0, -3.0394, 5.1791, -6.4772, 7.5411, -7.8998, 7.2166, -5.6645, 4.2915, -3.0583,
            1.8871, -0.8014, 0.2003,
        ];
        let filter = context.create_iir_filter(
            &Float64Array::from(&[1.0][..]),
            &Float64Array::from(&coefficients[..]),
        )?;
        let eq = context.create_biquad_filter()?;
        eq.set_type(BiquadFilterType::Highshelf);
        eq.frequency().set_value(2500.);
        eq.gain().set_value(5.);
        let compressor = context.create_dynamics_compressor()?;
        compressor.threshold().set_value(-12.);
        compressor.ratio().set_value(12.);
        let volume = context.create_gain()?;
        volume.gain().set_value(0.25);
        mixer.connect_with_audio_node(&filter)?;
        filter.connect_with_audio_node(&eq)?;
        eq.connect_with_audio_node(&compressor)?;
        compressor.connect_with_audio_node(&volume)?;
        volume.connect_with_audio_node(&context.destination())?;
        let rate = context.sample_rate();
        let len = rate as u32 * 2;
        let noise = context.create_buffer(2, len, rate)?;
        for channel in 0..2 {
            let samples: Vec<_> = (0..len).map(|_| (random() * 2. - 1.) as f32).collect();
            noise.copy_to_channel(&samples, channel)?;
        }
        Ok(Self {
            context,
            mixer,
            noise,
        })
    }
    fn play(&self) -> Result<(), JsValue> {
        let ctx = &self.context;
        let _ = ctx.resume();
        let now = ctx.current_time();
        let tone = ctx.create_oscillator()?;
        tone.set_type(OscillatorType::Sawtooth);
        let pitch = tone.frequency();
        pitch.set_value_at_time(PITCH[0].1, now)?;
        for &(time, hz) in PITCH {
            pitch.linear_ramp_to_value_at_time(hz, now + time)?;
        }
        let noise = ctx.create_buffer_source()?;
        noise.set_buffer(Some(&self.noise));
        noise.set_loop(true);
        let envelope = |level: f32| -> Result<GainNode, JsValue> {
            let node = ctx.create_gain()?;
            let gain = node.gain();
            gain.set_value_at_time(0., now)?;
            for &(time, value) in AMP {
                gain.linear_ramp_to_value_at_time(value * level, now + time)?;
            }
            node.connect_with_audio_node(&self.mixer)?;
            Ok(node)
        };
        let voiced = envelope(0.85)?;
        let breath = envelope(0.15)?;
        tone.connect_with_audio_node(&voiced)?;
        noise.connect_with_audio_node(&breath)?;
        tone.start_with_when(now)?;
        noise.start_with_when(now)?;
        tone.stop_with_when(now + 0.377)?;
        web_sys::AudioScheduledSourceNode::stop_with_when(&noise, now + 0.377)
    }
}
thread_local! {static VOICE:std::cell::RefCell<Option<Voice>>=const{std::cell::RefCell::new(None)};}
pub(super) fn play() {
    VOICE.with_borrow_mut(|voice| {
        if voice.is_none() {
            *voice = Voice::new().ok();
        }
        if let Some(voice) = voice {
            let _ = voice.play();
        }
    })
}
pub(super) fn stop() {
    VOICE.replace(None);
}
