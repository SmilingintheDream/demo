use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentMethod {
    Momo,
    BankTransfer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentStatus {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Payment {
    pub id: String,
    pub order_id: String,
    pub user_id: String,
    pub amount_vnd: u64,
    pub method: PaymentMethod,
    pub status: PaymentStatus,
    pub provider_ref: String,
}

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum PaymentError {
    #[error("Không tìm thấy giao dịch thanh toán '{0}'")]
    NotFound(String),

    #[error("Không có quyền xem giao dịch thanh toán này")]
    Forbidden,

    #[error("Số tiền thanh toán phải lớn hơn 0")]
    InvalidAmount,

    #[error("Mã đơn hàng không được để trống")]
    InvalidOrderId,

    #[error("Mã người dùng không được để trống")]
    InvalidUserId,

    #[error("Cổng thanh toán từ chối: {0}")]
    GatewayDeclined(String),

    #[error("Lỗi nội bộ thanh toán: {0}")]
    Internal(String),
}

impl Payment {
    pub fn validate_charge_input(
        order_id: &str,
        user_id: &str,
        amount_vnd: u64,
    ) -> Result<(), PaymentError> {
        if order_id.trim().is_empty() {
            return Err(PaymentError::InvalidOrderId);
        }
        if user_id.trim().is_empty() {
            return Err(PaymentError::InvalidUserId);
        }
        if amount_vnd == 0 {
            return Err(PaymentError::InvalidAmount);
        }
        Ok(())
    }
}

pub trait PaymentRepository: Send + Sync {
    fn next_id(&self) -> Result<String, PaymentError>;
    fn save(&self, payment: &Payment) -> Result<(), PaymentError>;
    fn find_by_id(&self, id: &str) -> Result<Option<Payment>, PaymentError>;
}

pub trait PaymentGateway: Send + Sync {
    fn charge(
        &self,
        order_id: &str,
        amount_vnd: u64,
        method: PaymentMethod,
    ) -> Result<String, PaymentError>;
}
