use flutter_rust_bridge::frb;

pub use blerivo_ffi::identify::{Protocol, ServiceData};

/// One service-data entry: its 16-bit UUID and the bytes after it.
#[frb(mirror(ServiceData))]
pub struct _ServiceData {
    pub uuid: u16,
    pub data: Vec<u8>,
}

#[frb(mirror(Protocol))]
pub enum _Protocol {
    MoyoungV2,
    ZhApricot,
    ZhBerry,
}

/// The protocol a watch speaks, from the service data in its Bluetooth advertisement.
#[frb(sync)]
pub fn identify(service_data: Vec<ServiceData>) -> Option<Protocol> {
    blerivo_ffi::identify::identify(service_data)
}
