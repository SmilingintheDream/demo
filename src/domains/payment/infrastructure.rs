use std::collections::HashMap;
use std::sync::RwLock;
use std::sync::atomic::{AtomicU64, Ordering};

use super::domain::{Payment, PaymentError, PaymentGateway, PaymentMethod, PaymentRepository};

const MOMO_MAX_AMOUNT_VND: u64 = 50_000_000;

pub struct InMemoryPaymentRepo {
    payments: RwLock<HashMap<String, Payment>>,
    seq: AtomicU64,
}

impl InMemoryPaymentRepo {
    pub fn new() -> Self {
        Self {
            payments: RwLock::new(HashMap::new()),
            seq: AtomicU64::new(1),
        }
    }
}

impl Default for InMemoryPaymentRepo {
    fn default() -> Self {
        Self::new()
    }
}

impl PaymentRepository for InMemoryPaymentRepo {
    fn next_id(&self) -> Result<String, PaymentError> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        Ok(format!("PAY-{n:04}"))
    }

    fn save(&self, payment: &Payment) -> Result<(), PaymentError> {
        let mut guard = self
            .payments
            .write()
            .map_err(|_| PaymentError::Internal(String::from("Lỗi ghi khóa kho thanh toán")))?;

        guard.insert(payment.id.clone(), payment.clone());
        Ok(())
    }

    fn find_by_id(&self, id: &str) -> Result<Option<Payment>, PaymentError> {
        let guard = self
            .payments
            .read()
            .map_err(|_| PaymentError::Internal(String::from("Lỗi đọc khóa kho thanh toán")))?;

        Ok(guard.get(id).cloned())
    }
}
pub struct MockPaymentGateway;

impl PaymentGateway for MockPaymentGateway {
    fn charge(
        &self,
        order_id: &str,
        amount_vnd: u64,
        method: PaymentMethod,
    ) -> Result<String, PaymentError> {
        match method {
            PaymentMethod::Momo => {
                if amount_vnd > MOMO_MAX_AMOUNT_VND {
                    return Err(PaymentError::GatewayDeclined(String::from(
                        "MoMo giới hạn tối đa 50.000.000đ mỗi giao dịch",
                    )));
                }
                Ok(format!("MOMO-{order_id}"))
            }
            PaymentMethod::BankTransfer => Ok(format!("BANK-{order_id}")),
        }
    }
}
