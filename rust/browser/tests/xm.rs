#![cfg(not(target_arch = "wasm32"))]
#[path = "../src/xm.rs"]
mod xm;

#[test]
fn tracker_matches_original_through_order_jump() {
    let output = include_bytes!("reference/xm.bin");
    let (song, reference) = output.split_at(output.len() - 750 * 2 * 256 * 4);
    assert!(xm::Player::load(&song[..100]).is_none());
    let mut player = xm::Player::load(song).unwrap();
    let mut left = [0.; 4096];
    let mut right = left;
    let mut frames = reference.as_chunks::<4>().0.iter();
    let mut peak = 0f32;
    for block in 0..750 {
        player.mix(&mut left, &mut right);
        for sample in left[..256].iter().chain(&right[..256]) {
            let expected = f32::from_le_bytes(*frames.next().unwrap());
            peak = peak.max(expected.abs());
            assert!(
                (sample - expected).abs() < 0.00001,
                "block {block}: got {sample}, expected {expected}"
            );
        }
    }
    assert!(peak > 0.1);
}
