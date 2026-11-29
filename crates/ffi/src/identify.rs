use blerivo_core::identify as core;

/// One service-data entry: its 16-bit UUID and the bytes after it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ServiceData {
    pub uuid: u16,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Protocol {
    MoyoungV2,
    ZhApricot,
    ZhBerry,
}

impl From<core::Protocol> for Protocol {
    fn from(protocol: core::Protocol) -> Self {
        match protocol {
            core::Protocol::MoyoungV2 => Protocol::MoyoungV2,
            core::Protocol::ZhApricot => Protocol::ZhApricot,
            core::Protocol::ZhBerry => Protocol::ZhBerry,
        }
    }
}

/// The protocol a watch speaks, from the service data in its Bluetooth advertisement.
#[uniffi::export]
pub fn identify(service_data: Vec<ServiceData>) -> Option<Protocol> {
    let entries: Vec<core::ServiceData<'_>> = service_data
        .iter()
        .map(|entry| core::ServiceData {
            uuid: entry.uuid,
            data: &entry.data,
        })
        .collect();
    core::identify(&entries).map(Protocol::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifies_a_moyoung_watch_from_its_feea_service_data() {
        let moyoung = ServiceData {
            uuid: 0xFEEA,
            data: b"MOY\x01\x02".to_vec(),
        };

        assert_eq!(identify(vec![moyoung]), Some(Protocol::MoyoungV2));
    }
}
