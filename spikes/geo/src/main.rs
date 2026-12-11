//! wkb reads EWKB (SRID and Z flags) but exposes no SRID: callers read it from the header.
fn main() {
    let path = std::env::args().nth(1).expect("path");
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let bytes = hex::decode(line.trim()).unwrap();
        let g = wkb::reader::read_wkb(&bytes).unwrap();
        use geo_traits::GeometryTrait;
        let le = bytes[0] == 1;
        let ty = if le { u32::from_le_bytes(bytes[1..5].try_into().unwrap()) } else { u32::from_be_bytes(bytes[1..5].try_into().unwrap()) };
        let srid = (ty & 0x2000_0000 != 0).then(|| if le { u32::from_le_bytes(bytes[5..9].try_into().unwrap()) } else { u32::from_be_bytes(bytes[5..9].try_into().unwrap()) });
        println!("{:?} srid={srid:?}", g.dim());
    }
}
