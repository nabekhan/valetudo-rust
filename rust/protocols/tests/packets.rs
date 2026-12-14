use serde_json::json;
use valetudo_protocols::{Error, miio, msmart::*};

#[test]
fn b8() {
    for wire in [
        "aa0eb800000000000002aa0122006b",
        "aa0db800000000000003aa01018c",
        "aa0dac00000001000102b0010191",
    ] {
        let bytes = hex::decode(wire).unwrap();
        let packet = Packet::decode(&bytes).unwrap();
        assert_eq!(packet.encode().unwrap(), bytes);
        for i in 0..bytes.len() {
            assert!(Packet::decode(&bytes[..i]).is_err());
        }
    }
    let mut packet = Packet::vacuum(3, &[]);
    let data = payload(1, &[]);
    packet.payload = &data;
    assert_eq!(
        hex::encode(packet.encode().unwrap()),
        "aa0db800000000000003aa01018c"
    );
    packet.payload = &[1; 246];
    assert_eq!(packet.encode().unwrap_err(), Error::Length);
}
#[test]
fn provisioning() {
    for wire in [
        "ee0180d500183138333239353934333937373939313337353561616161614c",
        "ee0180d000010051",
    ] {
        let mut bytes = hex::decode(wire).unwrap();
        let packet = Provisioning::decode(&bytes).unwrap();
        assert_eq!(packet.encode().unwrap(), bytes);
        assert_ne!(packet.command_id & RESPONSE, 0);
        bytes[2] ^= 1;
        assert_eq!(Provisioning::decode(&bytes).unwrap_err(), Error::Checksum);
    }
}
#[test]
fn node_miio_vectors() {
    let mut codec = miio::Codec::new([1; 16]);
    let cases: Vec<(Option<serde_json::Value>, String)> =
        serde_json::from_str(include_str!("miio.json")).unwrap();
    assert_eq!(cases.len(), 5);
    for (value, wire) in cases {
        let mut bytes = hex::decode(wire).unwrap();
        assert_eq!(
            codec.encode(value.as_ref(), 123, 1234567890).unwrap(),
            bytes
        );
        let packet = codec.decode(&bytes).unwrap();
        assert_eq!(
            (packet.stamp, packet.device_id, packet.message),
            (1234567890, 123, value)
        );
        if bytes.len() > 32 {
            bytes[32] ^= 1;
            assert!(matches!(codec.decode(&bytes), Err(Error::Checksum)));
        }
    }
}
#[test]
fn node_b8() {
    let fixtures: Vec<(String, serde_json::Value)> =
        serde_json::from_str(include_str!("b8.json")).unwrap();
    assert_eq!(fixtures.len(), 23);
    for (wire, expected) in fixtures {
        let bytes = hex::decode(&wire).unwrap();
        let packet = Packet::decode(&bytes).unwrap();
        assert_eq!(packet.encode().unwrap(), bytes);
        let actual = packet.parse().unwrap();
        if actual != expected {
            for (k, v) in expected.as_object().unwrap() {
                assert_eq!(actual.get(k), Some(v), "{wire} {k}")
            }
            assert_eq!(actual, expected, "{wire}");
        }
    }
}

#[test]
fn miio_handshake_and_stamp_expiry() {
    let stamp = miio::Stamp {
        value: 42,
        observed_ms: 1_000_000,
    };
    assert_eq!(stamp.at(999_000).unwrap(), 42);
    assert_eq!(stamp.at(1_119_999).unwrap(), 161);
    assert_eq!(stamp.at(1_120_000).unwrap(), 1120);
    let mut codec = miio::Codec::new([1; 16]);
    let mut handshake = miio::hello();
    let payload = json!({"id":1});
    let wire = miio::Codec::new([2; 16])
        .encode(Some(&payload), 3, 4)
        .unwrap();
    assert!(matches!(codec.decode(&wire), Err(Error::Checksum)));
    handshake[16..].fill(2);
    assert_eq!(codec.decode(&handshake).unwrap().token, Some([2; 16]));
    for sentinel in [0, 255] {
        handshake[16..].fill(sentinel);
        assert_eq!(
            codec.decode(&handshake).unwrap().token,
            Some([sentinel; 16])
        );
        assert_eq!(
            codec.decode(&wire).unwrap().message.as_ref(),
            Some(&payload)
        );
    }
    for i in 0..wire.len() {
        assert!(codec.decode(&wire[..i]).is_err())
    }
}

#[test]
fn msmart_invalid_frames() {
    for (wire, err) in [
        ("bb0eb800000000000002aa0122006b", Error::Magic),
        ("aa0db800000000000002aa0122006b", Error::Length),
        ("aa0eb800000000000002aa01220000", Error::Checksum),
    ] {
        assert_eq!(
            Packet::decode(&hex::decode(wire).unwrap()).unwrap_err(),
            err
        );
    }
    for (wire, err) in [
        ("ee0100d5", Error::Length),
        ("ef0180d000010051", Error::Magic),
        ("ee0180d000020052", Error::Length),
    ] {
        assert_eq!(
            Provisioning::decode(&hex::decode(wire).unwrap()).unwrap_err(),
            err
        );
    }
    assert_eq!(
        Packet::vacuum(3, &[0xaa, 1, 0x30, 3, 1])
            .parse()
            .unwrap_err(),
        Error::Length
    );
}
