use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use crate::domains::payment::application::{ChargePaymentCommand, ChargePaymentUseCase};
use crate::domains::payment::domain::{PaymentError, PaymentMethod, PaymentStatus};
use crate::domains::product::application::{ReleaseStockUseCase, ReserveStockUseCase};
use crate::domains::product::domain::ProductError;

use super::domain::{
    Order, OrderError, OrderRepository, PaymentMethodKind, PaymentProcessor, PaymentReceipt,
    PaymentReceiptStatus, ProductCatalog, ProductSnapshot,
};

pub struct InMemoryOrderRepo {
    orders: RwLock<HashMap<String, Order>>,
    seq: AtomicU64,
}

impl InMemoryOrderRepo {
    pub fn new() -> Self {
        Self {
            orders: RwLock::new(HashMap::new()),
            seq: AtomicU64::new(1),
        }
    }
}

impl Default for InMemoryOrderRepo {
    fn default() -> Self {
        Self::new()
    }
}

impl OrderRepository for InMemoryOrderRepo {
    fn next_id(&self) -> Result<String, OrderError> {
        let n = self.seq.fetch_add(1, Ordering::Relaxed);
        Ok(format!("ORD-{n:04}"))
    }

    fn save(&self, order: &Order) -> Result<(), OrderError> {
        let mut guard = self
            .orders
            .write()
            .map_err(|_| OrderError::Internal(String::from("Lỗi ghi khóa kho đơn hàng")))?;
        guard.insert(order.id.clone(), order.clone());
        Ok(())
    }

    fn find_by_id(&self, id: &str) -> Result<Option<Order>, OrderError> {
        let guard = self
            .orders
            .read()
            .map_err(|_| OrderError::Internal(String::from("Lỗi đọc khóa kho đơn hàng")))?;
        Ok(guard.get(id).cloned())
    }

    fn begin_payment(&self, id: &str, requester_user_id: &str) -> Result<Order, OrderError> {
        let mut guard = self
            .orders
            .write()
            .map_err(|_| OrderError::Internal(String::from("Lỗi ghi khóa kho đơn hàng")))?;

        let order = guard
            .get_mut(id)
            .ok_or_else(|| OrderError::OrderNotFound(id.to_string()))?;

        order.ensure_owner(requester_user_id)?;
        order.begin_payment()?;
        Ok(order.clone())
    }

    fn abort_payment(&self, id: &str) -> Result<(), OrderError> {
        let mut guard = self
            .orders
            .write()
            .map_err(|_| OrderError::Internal(String::from("Lỗi ghi khóa kho đơn hàng")))?;

        if let Some(order) = guard.get_mut(id) {
            order.abort_payment();
        }
        Ok(())
    }
}

impl From<ProductError> for OrderError {
    fn from(err: ProductError) -> Self {
        let msg = err.to_string();
        match err {
            ProductError::NotFound(id) => OrderError::ProductNotFound(id),
            ProductError::InvalidQuantity => OrderError::InvalidQuantity,
            ProductError::OutOfStock { .. } => OrderError::OutOfStock(msg),
            ProductError::Internal(reason) => OrderError::Internal(reason),
        }
    }
}

impl From<PaymentError> for OrderError {
    fn from(err: PaymentError) -> Self {
        let msg = err.to_string();
        match err {
            PaymentError::GatewayDeclined(reason) => OrderError::PaymentDeclined(reason),
            PaymentError::InvalidAmount
            | PaymentError::InvalidOrderId
            | PaymentError::InvalidUserId => OrderError::InvalidPaymentInput(msg),
            PaymentError::Internal(reason) => OrderError::Internal(reason),
            PaymentError::NotFound(_) | PaymentError::Forbidden => OrderError::Internal(msg),
        }
    }
}
pub struct LocalProductCatalogAdapter {
    reserve_uc: Arc<ReserveStockUseCase>,
    release_uc: Arc<ReleaseStockUseCase>,
}

impl LocalProductCatalogAdapter {
    pub fn new(reserve_uc: Arc<ReserveStockUseCase>, release_uc: Arc<ReleaseStockUseCase>) -> Self {
        Self {
            reserve_uc,
            release_uc,
        }
    }
}

impl ProductCatalog for LocalProductCatalogAdapter {
    fn reserve_item(&self, product_id: &str, quantity: u32) -> Result<ProductSnapshot, OrderError> {
        let product = self.reserve_uc.execute(product_id, quantity)?;

        Ok(ProductSnapshot {
            id: product.id,
            name: product.name,
            price_vnd: product.price_vnd,
        })
    }

    fn release_item(&self, product_id: &str, quantity: u32) -> Result<(), OrderError> {
        self.release_uc.execute(product_id, quantity)?;
        Ok(())
    }
}

pub struct LocalPaymentAdapter {
    charge_uc: Arc<ChargePaymentUseCase>,
}

impl LocalPaymentAdapter {
    pub fn new(charge_uc: Arc<ChargePaymentUseCase>) -> Self {
        Self { charge_uc }
    }
}

impl PaymentProcessor for LocalPaymentAdapter {
    fn charge(
        &self,
        order_id: &str,
        user_id: &str,
        amount_vnd: u64,
        method: PaymentMethodKind,
    ) -> Result<PaymentReceipt, OrderError> {
        let payment_method = match method {
            PaymentMethodKind::Momo => PaymentMethod::Momo,
            PaymentMethodKind::BankTransfer => PaymentMethod::BankTransfer,
        };

        let payment = self.charge_uc.execute(ChargePaymentCommand {
            order_id: order_id.to_string(),
            user_id: user_id.to_string(),
            amount_vnd,
            method: payment_method,
        })?;

        let status = match payment.status {
            PaymentStatus::Succeeded => PaymentReceiptStatus::Succeeded,
            PaymentStatus::Failed => PaymentReceiptStatus::Failed,
        };

        Ok(PaymentReceipt {
            payment_id: payment.id,
            order_id: payment.order_id,
            user_id: payment.user_id,
            amount_vnd: payment.amount_vnd,
            method,
            status,
            provider_ref: payment.provider_ref,
        })
    }
}
