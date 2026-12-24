use std::io::{self, Cursor, Write};

use byteorder::{NetworkEndian, WriteBytesExt};
use either::Either;
use zerocopy::{byteorder::network_endian::I32, FromBytes, Immutable, IntoBytes, TryFromBytes};

use aquatic_peer_id::PeerId;

use super::common::*;

const PROTOCOL_IDENTIFIER: i64 = 4_497_486_125_440;

#[derive(PartialEq, Eq, Clone, Debug)]
pub enum Request {
    Connect(ConnectRequest),
    Announce(AnnounceRequest),
    Scrape(ScrapeRequest),
}

impl Request {
    pub fn write_bytes(&self, bytes: &mut impl Write) -> Result<(), io::Error> {
        match self {
            Request::Connect(r) => r.write_bytes(bytes),
            Request::Announce(r) => r.write_bytes(bytes),
            Request::Scrape(r) => r.write_bytes(bytes),
        }
    }

    pub fn parse_bytes(bytes: &[u8], max_scrape_torrents: u8) -> Result<Self, RequestParseError> {
        let action = bytes
            .get(8..12)
            .map(|bytes| I32::from_bytes(bytes.try_into().unwrap()))
            .ok_or_else(|| RequestParseError::unsendable_text("Couldn't parse action"))?;

        match action.get() {
            // Connect
            0 => {
                let mut bytes = Cursor::new(bytes);

                let protocol_identifier =
                    read_i64_ne(&mut bytes).map_err(RequestParseError::unsendable_io)?;
                let _action = read_i32_ne(&mut bytes).map_err(RequestParseError::unsendable_io)?;
                let transaction_id = read_i32_ne(&mut bytes)
                    .map(TransactionId)
                    .map_err(RequestParseError::unsendable_io)?;

                if protocol_identifier.get() == PROTOCOL_IDENTIFIER {
                    Ok((ConnectRequest { transaction_id }).into())
                } else {
                    Err(RequestParseError::unsendable_text(
                        "Protocol identifier missing",
                    ))
                }
            }
            // Announce
            1 => {
                let (request, _rest) = AnnounceRequest::try_read_from_prefix(bytes)
                    .map_err(|_| RequestParseError::unsendable_text("invalid data"))?;

                if request.port.0.get() == 0 {
                    Err(RequestParseError::sendable_text(
                        "Port can't be 0",
                        request.connection_id,
                        request.transaction_id,
                    ))
                } else {
                    Ok(Request::Announce(request))
                }
            }
            // Scrape
            2 => {
                let mut bytes = Cursor::new(bytes);

                let connection_id = read_i64_ne(&mut bytes)
                    .map(ConnectionId)
                    .map_err(RequestParseError::unsendable_io)?;
                let _action = read_i32_ne(&mut bytes).map_err(RequestParseError::unsendable_io)?;
                let transaction_id = read_i32_ne(&mut bytes)
                    .map(TransactionId)
                    .map_err(RequestParseError::unsendable_io)?;

                let remaining_bytes = {
                    let position = bytes.position() as usize;
                    let inner = bytes.into_inner();

                    // Slice will be empty if position == inner.len()
                    &inner[position..]
                };

                if remaining_bytes.is_empty() {
                    return Err(RequestParseError::sendable_text(
                        "Full scrapes are not allowed",
                        connection_id,
                        transaction_id,
                    ));
                }

                let info_hashes = <[InfoHash]>::ref_from_bytes(remaining_bytes).map_err(|_| {
                    RequestParseError::sendable_text(
                        "Invalid info hash list",
                        connection_id,
                        transaction_id,
                    )
                })?;

                let info_hashes = Vec::from(
                    &info_hashes[..(max_scrape_torrents as usize).min(info_hashes.len())],
                );

                Ok((ScrapeRequest {
                    connection_id,
                    transaction_id,
                    info_hashes,
                })
                .into())
            }

            _ => Err(RequestParseError::unsendable_text("Invalid action")),
        }
    }
}

impl From<ConnectRequest> for Request {
    fn from(r: ConnectRequest) -> Self {
        Self::Connect(r)
    }
}

impl From<AnnounceRequest> for Request {
    fn from(r: AnnounceRequest) -> Self {
        Self::Announce(r)
    }
}

impl From<ScrapeRequest> for Request {
    fn from(r: ScrapeRequest) -> Self {
        Self::Scrape(r)
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub struct ConnectRequest {
    pub transaction_id: TransactionId,
}

impl ConnectRequest {
    pub fn write_bytes(&self, bytes: &mut impl Write) -> Result<(), io::Error> {
        bytes.write_i64::<NetworkEndian>(PROTOCOL_IDENTIFIER)?;
        bytes.write_i32::<NetworkEndian>(0)?;
        bytes.write_all(self.transaction_id.as_bytes())?;

        Ok(())
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug, IntoBytes, TryFromBytes, Immutable)]
#[repr(C, packed)]
pub struct AnnounceRequest {
    pub connection_id: ConnectionId,
    /// This field is only present to enable zero-copy serialization and
    /// deserialization.
    pub action_placeholder: AnnounceActionPlaceholder,
    pub transaction_id: TransactionId,
    pub info_hash: InfoHash,
    pub peer_id: PeerId,
    pub bytes_downloaded: NumberOfBytes,
    pub bytes_left: NumberOfBytes,
    pub bytes_uploaded: NumberOfBytes,
    pub event: AnnounceEvent,
    pub ip_address: Ipv4AddrBytes,
    pub key: PeerKey,
    pub peers_wanted: NumberOfPeers,
    pub port: Port,
}

impl AnnounceRequest {
    pub fn write_bytes(&self, bytes: &mut impl Write) -> Result<(), io::Error> {
        bytes.write_all(self.as_bytes())
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug, IntoBytes, TryFromBytes, Immutable)]
#[repr(i32)]
pub enum AnnounceActionPlaceholder {
    Announce = 1_i32.to_be(),
}

impl Default for AnnounceActionPlaceholder {
    fn default() -> Self {
        Self::Announce
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug, IntoBytes, TryFromBytes, Immutable)]
#[repr(i32)]
pub enum AnnounceEvent {
    Started = 2_i32.to_be(),
    Stopped = 3_i32.to_be(),
    Completed = 1_i32.to_be(),
    None = 0_i32.to_be(),
    /// A partial seed is not downloading more data. Event 4 is used by
    /// libtorrent and the reference bittorrent-tracker implementation.
    Paused = 4_i32.to_be(),
}

#[derive(PartialEq, Eq, Clone, Debug)]
pub struct ScrapeRequest {
    pub connection_id: ConnectionId,
    pub transaction_id: TransactionId,
    pub info_hashes: Vec<InfoHash>,
}

impl ScrapeRequest {
    pub fn write_bytes(&self, bytes: &mut impl Write) -> Result<(), io::Error> {
        bytes.write_all(self.connection_id.as_bytes())?;
        bytes.write_i32::<NetworkEndian>(2)?;
        bytes.write_all(self.transaction_id.as_bytes())?;
        bytes.write_all((*self.info_hashes.as_slice()).as_bytes())?;

        Ok(())
    }
}

#[derive(Debug)]
pub enum RequestParseError {
    Sendable {
        connection_id: ConnectionId,
        transaction_id: TransactionId,
        err: &'static str,
    },
    Unsendable {
        err: Either<io::Error, &'static str>,
    },
}

impl RequestParseError {
    pub fn sendable_text(
        text: &'static str,
        connection_id: ConnectionId,
        transaction_id: TransactionId,
    ) -> Self {
        Self::Sendable {
            connection_id,
            transaction_id,
            err: text,
        }
    }
    pub fn unsendable_io(err: io::Error) -> Self {
        Self::Unsendable {
            err: Either::Left(err),
        }
    }
    pub fn unsendable_text(text: &'static str) -> Self {
        Self::Unsendable {
            err: Either::Right(text),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU16;

    use quickcheck::TestResult;
    use quickcheck_macros::quickcheck;
    use zerocopy::network_endian::{I32, I64};

    use super::*;

    impl quickcheck::Arbitrary for AnnounceEvent {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            match u8::arbitrary(g) % 5 {
                0 => Self::None,
                1 => Self::Completed,
                2 => Self::Started,
                3 => Self::Stopped,
                _ => Self::Paused,
            }
        }
    }

    impl quickcheck::Arbitrary for ConnectRequest {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            Self {
                transaction_id: TransactionId(I32::new(i32::arbitrary(g))),
            }
        }
    }

    impl quickcheck::Arbitrary for AnnounceRequest {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            Self {
                connection_id: ConnectionId(I64::new(i64::arbitrary(g))),
                action_placeholder: AnnounceActionPlaceholder::default(),
                transaction_id: TransactionId(I32::new(i32::arbitrary(g))),
                info_hash: InfoHash::arbitrary(g),
                peer_id: PeerId::arbitrary(g),
                bytes_downloaded: NumberOfBytes(I64::new(i64::arbitrary(g))),
                bytes_uploaded: NumberOfBytes(I64::new(i64::arbitrary(g))),
                bytes_left: NumberOfBytes(I64::new(i64::arbitrary(g))),
                event: AnnounceEvent::arbitrary(g).into(),
                ip_address: Ipv4AddrBytes::arbitrary(g),
                key: PeerKey::new(i32::arbitrary(g)),
                peers_wanted: NumberOfPeers(I32::new(i32::arbitrary(g))),
                port: Port::new(quickcheck::Arbitrary::arbitrary(g)),
            }
        }
    }

    impl quickcheck::Arbitrary for ScrapeRequest {
        fn arbitrary(g: &mut quickcheck::Gen) -> Self {
            let info_hashes = (0..u8::arbitrary(g))
                .map(|_| InfoHash::arbitrary(g))
                .collect();

            Self {
                connection_id: ConnectionId(I64::new(i64::arbitrary(g))),
                transaction_id: TransactionId(I32::new(i32::arbitrary(g))),
                info_hashes,
            }
        }
    }

    fn same_after_conversion(request: Request) -> bool {
        let mut buf = Vec::new();

        request.clone().write_bytes(&mut buf).unwrap();
        let r2 = Request::parse_bytes(&buf[..], ::std::u8::MAX).unwrap();

        let success = request == r2;

        if !success {
            ::pretty_assertions::assert_eq!(request, r2);
        }

        success
    }

    #[quickcheck]
    fn test_connect_request_convert_identity(request: ConnectRequest) -> bool {
        same_after_conversion(request.into())
    }

    #[quickcheck]
    fn test_announce_request_convert_identity(request: AnnounceRequest) -> bool {
        same_after_conversion(request.into())
    }

    #[quickcheck]
    fn test_scrape_request_convert_identity(request: ScrapeRequest) -> TestResult {
        if request.info_hashes.is_empty() {
            return TestResult::discard();
        }

        TestResult::from_bool(same_after_conversion(request.into()))
    }

    #[test]
    fn test_various_input_lengths() {
        for action in 0i32..4 {
            for max_scrape_torrents in 0..3 {
                for num_bytes in 0..256 {
                    let mut request_bytes =
                        ::std::iter::repeat(0).take(num_bytes).collect::<Vec<_>>();

                    if let Some(action_bytes) = request_bytes.get_mut(8..12) {
                        action_bytes.copy_from_slice(&action.to_be_bytes())
                    }

                    // Should never panic
                    let _ = Request::parse_bytes(&request_bytes, max_scrape_torrents);
                }
            }
        }
    }

    #[test]
    fn test_scrape_request_with_no_info_hashes() {
        let mut request_bytes = Vec::new();

        request_bytes.extend(0i64.to_be_bytes());
        request_bytes.extend(2i32.to_be_bytes());
        request_bytes.extend(0i32.to_be_bytes());

        Request::parse_bytes(&request_bytes, 1).unwrap_err();
    }

    #[test]
    fn test_announce_paused_event_four() {
        let mut request_bytes = Vec::new();

        request_bytes.extend(123i64.to_be_bytes()); // Connection ID
        request_bytes.extend(1i32.to_be_bytes()); // Action = announce
        request_bytes.extend(33i32.to_be_bytes()); // Transaction ID
        request_bytes.extend([1; 20]); // Info hash
        request_bytes.extend([2; 20]); // Peer ID
        request_bytes.extend(1i64.to_be_bytes()); // Downloaded
        request_bytes.extend(2i64.to_be_bytes()); // Left
        request_bytes.extend(3i64.to_be_bytes()); // Uploaded
        request_bytes.extend(4i32.to_be_bytes()); // Event = paused (implementation convention)
        request_bytes.extend([0; 4]); // IP
        request_bytes.extend(55i32.to_be_bytes()); // Key
        request_bytes.extend(21i32.to_be_bytes()); // numwant
        request_bytes.extend(8080u16.to_be_bytes()); // Port

        let request = Request::parse_bytes(&request_bytes, u8::MAX).unwrap();
        assert!(matches!(
            &request,
            Request::Announce(AnnounceRequest {
                event: AnnounceEvent::Paused,
                ..
            })
        ));

        let mut encoded = Vec::new();
        request.write_bytes(&mut encoded).unwrap();
        assert_eq!(
            Request::parse_bytes(&encoded, u8::MAX).unwrap(),
            request
        );
    }

    #[test]
    fn test_announce() {
        let mut request_bytes = Vec::new();

        // https://www.bittorrent.org/beps/bep_0015.html
        // https://libtorrent.org/udp_tracker_protocol.html
        request_bytes.extend(123i64.to_be_bytes()); // ConnectionId
        request_bytes.extend(1i32.to_be_bytes()); // Action (1 = announce)
        request_bytes.extend(33i32.to_be_bytes()); // Transaction ID
        request_bytes.extend([1; 20]); // Info hash
        request_bytes.extend([2; 20]); // Peer id
        request_bytes.extend(1i64.to_be_bytes()); // Downloaded
        request_bytes.extend(2i64.to_be_bytes()); // Left
        request_bytes.extend(3i64.to_be_bytes()); // Uploaded
        request_bytes.extend(0i32.to_be_bytes()); // Event = none
        request_bytes.extend([0; 4]); // IP
        request_bytes.extend(55i32.to_be_bytes()); // Key
        request_bytes.extend(21i32.to_be_bytes()); // numwant
        request_bytes.extend(8080u16.to_be_bytes()); // Port
        request_bytes.extend(0u16.to_be_bytes()); // Extensions

        match Request::parse_bytes(&request_bytes, 1) {
            Ok(Request::Announce(AnnounceRequest {
                connection_id,
                action_placeholder,
                transaction_id,
                info_hash,
                peer_id,
                bytes_downloaded,
                bytes_left,
                bytes_uploaded,
                event,
                ip_address,
                key,
                peers_wanted,
                port,
            })) => {
                assert_eq!(connection_id, ConnectionId::new(123));
                assert_eq!(action_placeholder, AnnounceActionPlaceholder::Announce);
                assert_eq!(transaction_id, TransactionId::new(33));
                assert_eq!(info_hash, InfoHash([1; 20]));
                assert_eq!(peer_id, PeerId([2; 20]));
                assert_eq!(bytes_downloaded, NumberOfBytes::new(1));
                assert_eq!(bytes_left, NumberOfBytes::new(2));
                assert_eq!(bytes_uploaded, NumberOfBytes::new(3));
                assert_eq!(event, AnnounceEvent::None);
                assert_eq!(ip_address, Ipv4AddrBytes([0; 4]));
                assert_eq!(key, PeerKey::new(55));
                assert_eq!(peers_wanted, NumberOfPeers::new(21));
                assert_eq!(port, Port::new(NonZeroU16::new(8080).unwrap()));
            }
            request => {
                panic!("request: {:?}", request)
            }
        }
    }
}
