#![allow(clippy::result_large_err)]
pub mod proto {
    tonic::include_proto!("shop.v1");
}

pub mod domains;
pub mod shared;
