use std::collections::HashMap;
use std::sync::Arc;

use super::domain::{
    CheckoutDomainService, DiscountPolicy, Order, OrderError, OrderItemInput, OrderRepository,
    PaymentMethodKind, PaymentProcessor, PaymentReceipt, ProductCatalog, ProductSnapshot,
};

pub struct CreateOrderCommand {
    pub user_id: String,
    pub items: Vec<OrderItemInput>,
    pub discount_code: String,
}

fn normalize_and_merge_items(items: &[OrderItemInput]) -> Result<Vec<(String, u32)>, OrderError> {
    if items.is_empty() {
        return Err(OrderError::EmptyItems);
    }

    let mut merged: Vec<(String, u32)> = Vec::with_capacity(items.len());
    let mut index_by_id: HashMap<&str, usize> = HashMap::with_capacity(items.len());

    for item in items {
        let id = item.product_id.trim();
        if id.is_empty() {
            return Err(OrderError::ProductNotFound(String::new()));
        }
        if item.quantity == 0 {
            return Err(OrderError::InvalidQuantity);
        }

        if let Some(&idx) = index_by_id.get(id) {
            merged[idx].1 = merged[idx]
                .1
                .checked_add(item.quantity)
                .ok_or(OrderError::AmountOverflow)?;
        } else {
            index_by_id.insert(id, merged.len());
            merged.push((id.to_string(), item.quantity));
        }
    }

    Ok(merged)
}

struct StockReservationGuard<'a> {
    catalog: &'a dyn ProductCatalog,
    lines: Vec<(ProductSnapshot, u32)>,
    committed: bool,
}

impl<'a> StockReservationGuard<'a> {
    fn new(catalog: &'a dyn ProductCatalog, capacity: usize) -> Self {
        Self {
            catalog,
            lines: Vec::with_capacity(capacity),
            committed: false,
        }
    }

    fn reserve(&mut self, product_id: &str, quantity: u32) -> Result<(), OrderError> {
        let snapshot = self.catalog.reserve_item(product_id, quantity)?;
        self.lines.push((snapshot, quantity));
        Ok(())
    }

    fn lines(&self) -> &[(ProductSnapshot, u32)] {
        &self.lines
    }

    fn commit(mut self) {
        self.committed = true;
    }
}

impl Drop for StockReservationGuard<'_> {
    fn drop(&mut self) {
        if !self.committed {
            for (snapshot, quantity) in self.lines.iter().rev() {
                if let Err(err) = self.catalog.release_item(&snapshot.id, *quantity) {
                    eprintln!(
                        "[LỖI ROLLBACK] Không thể hoàn kho sản phẩm '{}' (x{}): {err}",
                        snapshot.id, quantity
                    );
                }
            }
        }
    }
}

pub struct CreateOrderUseCase {
    order_repo: Arc<dyn OrderRepository>,
    catalog: Arc<dyn ProductCatalog>,
}

impl CreateOrderUseCase {
    pub fn new(order_repo: Arc<dyn OrderRepository>, catalog: Arc<dyn ProductCatalog>) -> Self {
        Self {
            order_repo,
            catalog,
        }
    }

    pub fn execute(&self, cmd: CreateOrderCommand) -> Result<Order, OrderError> {
        let user_id = cmd.user_id.trim();
        if user_id.is_empty() {
            return Err(OrderError::InvalidUserId);
        }

        let merged_items = normalize_and_merge_items(&cmd.items)?;
        let discount = DiscountPolicy::from_code(&cmd.discount_code)?;

        let mut reservation = StockReservationGuard::new(self.catalog.as_ref(), merged_items.len());
        for (product_id, quantity) in &merged_items {
            reservation.reserve(product_id, *quantity)?;
        }

        let mut order = CheckoutDomainService::build_order(
            String::new(),
            user_id.to_string(),
            reservation.lines(),
            discount,
        )?;
        order.id = self.order_repo.next_id()?;
        self.order_repo.save(&order)?;

        reservation.commit();
        Ok(order)
    }
}

pub struct GetOrderUseCase {
    order_repo: Arc<dyn OrderRepository>,
}

impl GetOrderUseCase {
    pub fn new(order_repo: Arc<dyn OrderRepository>) -> Self {
        Self { order_repo }
    }

    pub fn execute(&self, order_id: &str, requester_user_id: &str) -> Result<Order, OrderError> {
        let clean_id = order_id.trim();
        let order = self
            .order_repo
            .find_by_id(clean_id)?
            .ok_or_else(|| OrderError::OrderNotFound(clean_id.to_string()))?;

        order.ensure_owner(requester_user_id)?;
        Ok(order)
    }
}

pub struct PayOrderCommand {
    pub order_id: String,
    pub user_id: String,
    pub method: PaymentMethodKind,
}

#[derive(Debug)]
pub struct PayOrderResult {
    pub order: Order,
    pub payment: PaymentReceipt,
}

pub struct PayOrderUseCase {
    order_repo: Arc<dyn OrderRepository>,
    payment_processor: Arc<dyn PaymentProcessor>,
}

impl PayOrderUseCase {
    pub fn new(
        order_repo: Arc<dyn OrderRepository>,
        payment_processor: Arc<dyn PaymentProcessor>,
    ) -> Self {
        Self {
            order_repo,
            payment_processor,
        }
    }

    pub fn execute(&self, cmd: PayOrderCommand) -> Result<PayOrderResult, OrderError> {
        let order_id = cmd.order_id.trim();

        let mut order = self.order_repo.begin_payment(order_id, &cmd.user_id)?;

        let receipt = match self.payment_processor.charge(
            &order.id,
            &order.user_id,
            order.total_vnd,
            cmd.method,
        ) {
            Ok(receipt) => receipt,
            Err(err) => {
                if let Err(abort_err) = self.order_repo.abort_payment(&order.id) {
                    eprintln!(
                        "[LỖI HOÀN TRẠNG THÁI] Không đưa đơn '{}' về PendingPayment: {abort_err}",
                        order.id
                    );
                }
                return Err(err);
            }
        };

        if let Err(err) = CheckoutDomainService::settle_order(&mut order, &receipt)
            .and_then(|()| self.order_repo.save(&order))
        {
            if let Err(abort_err) = self.order_repo.abort_payment(&order.id) {
                eprintln!(
                    "[LỖI HOÀN TRẠNG THÁI] Không đưa đơn '{}' về PendingPayment: {abort_err}",
                    order.id
                );
            }
            return Err(err);
        }

        Ok(PayOrderResult {
            order,
            payment: receipt,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::order::domain::{OrderStatus, PaymentReceiptStatus};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    struct FakeOrderRepo {
        orders: Mutex<HashMap<String, Order>>,
        seq: AtomicU64,
    }

    impl FakeOrderRepo {
        fn new() -> Self {
            Self {
                orders: Mutex::new(HashMap::new()),
                seq: AtomicU64::new(1),
            }
        }
    }

    impl OrderRepository for FakeOrderRepo {
        fn next_id(&self) -> Result<String, OrderError> {
            let n = self.seq.fetch_add(1, Ordering::Relaxed);
            Ok(format!("ORD-TEST-{n}"))
        }

        fn save(&self, order: &Order) -> Result<(), OrderError> {
            self.orders
                .lock()
                .unwrap()
                .insert(order.id.clone(), order.clone());
            Ok(())
        }

        fn find_by_id(&self, id: &str) -> Result<Option<Order>, OrderError> {
            Ok(self.orders.lock().unwrap().get(id).cloned())
        }

        fn begin_payment(&self, id: &str, requester_user_id: &str) -> Result<Order, OrderError> {
            let mut guard = self.orders.lock().unwrap();
            let order = guard
                .get_mut(id)
                .ok_or_else(|| OrderError::OrderNotFound(id.to_string()))?;
            order.ensure_owner(requester_user_id)?;
            order.begin_payment()?;
            Ok(order.clone())
        }

        fn abort_payment(&self, id: &str) -> Result<(), OrderError> {
            let mut guard = self.orders.lock().unwrap();
            if let Some(order) = guard.get_mut(id) {
                order.abort_payment();
            }
            Ok(())
        }
    }

    struct FakeProductCatalog {
        stock: Mutex<HashMap<String, (ProductSnapshot, u32)>>,
        reserve_calls: Mutex<u32>,
    }

    impl FakeProductCatalog {
        fn seeded() -> Self {
            let mut map = HashMap::new();
            map.insert(
                String::from("P1"),
                (
                    ProductSnapshot {
                        id: String::from("P1"),
                        name: String::from("Bàn phím"),
                        price_vnd: 1_000_000,
                    },
                    5,
                ),
            );
            map.insert(
                String::from("P2"),
                (
                    ProductSnapshot {
                        id: String::from("P2"),
                        name: String::from("Tai nghe"),
                        price_vnd: 750_000,
                    },
                    1,
                ),
            );
            Self {
                stock: Mutex::new(map),
                reserve_calls: Mutex::new(0),
            }
        }

        fn stock_of(&self, id: &str) -> u32 {
            self.stock.lock().unwrap().get(id).unwrap().1
        }
    }

    impl ProductCatalog for FakeProductCatalog {
        fn reserve_item(
            &self,
            product_id: &str,
            quantity: u32,
        ) -> Result<ProductSnapshot, OrderError> {
            *self.reserve_calls.lock().unwrap() += 1;
            let mut guard = self.stock.lock().unwrap();
            let (snap, avail) = guard
                .get_mut(product_id)
                .ok_or_else(|| OrderError::ProductNotFound(product_id.to_string()))?;
            if *avail < quantity {
                return Err(OrderError::OutOfStock(format!("Thiếu hàng {product_id}")));
            }
            *avail -= quantity;
            Ok(snap.clone())
        }

        fn release_item(&self, product_id: &str, quantity: u32) -> Result<(), OrderError> {
            let mut guard = self.stock.lock().unwrap();
            if let Some((_, avail)) = guard.get_mut(product_id) {
                *avail += quantity;
            }
            Ok(())
        }
    }

    struct FakePaymentProcessor {
        calls: Mutex<u32>,
        should_decline: AtomicBool,
    }

    impl FakePaymentProcessor {
        fn accepting() -> Self {
            Self {
                calls: Mutex::new(0),
                should_decline: AtomicBool::new(false),
            }
        }
    }

    impl PaymentProcessor for FakePaymentProcessor {
        fn charge(
            &self,
            order_id: &str,
            user_id: &str,
            amount_vnd: u64,
            method: PaymentMethodKind,
        ) -> Result<PaymentReceipt, OrderError> {
            *self.calls.lock().unwrap() += 1;
            if self.should_decline.load(Ordering::Relaxed) {
                return Err(OrderError::PaymentDeclined(String::from(
                    "Cổng thanh toán từ chối",
                )));
            }
            Ok(PaymentReceipt {
                payment_id: String::from("PAY-TEST-1"),
                order_id: order_id.to_string(),
                user_id: user_id.to_string(),
                amount_vnd,
                method,
                status: PaymentReceiptStatus::Succeeded,
                provider_ref: String::from("REF-1"),
            })
        }
    }

    #[test]
    fn create_order_rolls_back_stock_when_second_item_fails() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let uc = CreateOrderUseCase::new(repo, catalog.clone());

        let err = uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![
                    OrderItemInput {
                        product_id: String::from("P1"),
                        quantity: 2,
                    },
                    OrderItemInput {
                        product_id: String::from("P2"),
                        quantity: 5,
                    },
                ],
                discount_code: String::new(),
            })
            .unwrap_err();

        assert!(matches!(err, OrderError::OutOfStock(_)));
        assert_eq!(catalog.stock_of("P1"), 5);
        assert_eq!(catalog.stock_of("P2"), 1);
    }

    #[test]
    fn create_order_rejects_invalid_discount_before_reserving_stock() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let uc = CreateOrderUseCase::new(repo, catalog.clone());

        let err = uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![OrderItemInput {
                    product_id: String::from("P1"),
                    quantity: 1,
                }],
                discount_code: String::from("BAD_CODE"),
            })
            .unwrap_err();

        assert!(matches!(err, OrderError::InvalidDiscountCode(_)));
        assert_eq!(*catalog.reserve_calls.lock().unwrap(), 0);
    }

    #[test]
    fn create_order_merges_duplicate_product_ids() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let uc = CreateOrderUseCase::new(repo, catalog.clone());

        let order = uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![
                    OrderItemInput {
                        product_id: String::from("P1"),
                        quantity: 1,
                    },
                    OrderItemInput {
                        product_id: String::from(" P1 "),
                        quantity: 2,
                    },
                ],
                discount_code: String::new(),
            })
            .unwrap();

        assert_eq!(*catalog.reserve_calls.lock().unwrap(), 1);
        assert_eq!(order.items.len(), 1);
        assert_eq!(order.items[0].quantity, 3);
        assert_eq!(order.total_vnd, 3_000_000);
        assert_eq!(catalog.stock_of("P1"), 2);
    }

    #[test]
    fn create_order_rolls_back_stock_and_keeps_seq_when_vip100k_below_min() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let uc = CreateOrderUseCase::new(repo.clone(), catalog.clone());

        let err = uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![OrderItemInput {
                    product_id: String::from("P2"),
                    quantity: 1,
                }],
                discount_code: String::from("VIP100K"),
            })
            .unwrap_err();

        assert_eq!(
            err,
            OrderError::DiscountMinSubtotalNotMet {
                min_subtotal: 1_000_000,
                actual_subtotal: 750_000,
            }
        );
        assert_eq!(catalog.stock_of("P2"), 1);
        assert_eq!(repo.next_id().unwrap(), "ORD-TEST-1");
    }

    #[test]
    fn create_order_and_pay_order_full_flow() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let payment_processor = Arc::new(FakePaymentProcessor::accepting());

        let create_uc = CreateOrderUseCase::new(repo.clone(), catalog.clone());
        let pay_uc = PayOrderUseCase::new(repo, payment_processor.clone());

        let order = create_uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![OrderItemInput {
                    product_id: String::from("P1"),
                    quantity: 2,
                }],
                discount_code: String::from("SALE10"),
            })
            .unwrap();

        assert_eq!(order.total_vnd, 1_800_000);
        assert_eq!(catalog.stock_of("P1"), 3);

        let paid = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id,
                user_id: String::from("U01"),
                method: PaymentMethodKind::Momo,
            })
            .unwrap();

        assert_eq!(paid.order.status, OrderStatus::Paid);
        assert_eq!(paid.payment.amount_vnd, 1_800_000);
        assert_eq!(*payment_processor.calls.lock().unwrap(), 1);
    }

    #[test]
    fn pay_order_rejects_other_user_and_double_payment() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let payment_processor = Arc::new(FakePaymentProcessor::accepting());

        let create_uc = CreateOrderUseCase::new(repo.clone(), catalog);
        let pay_uc = PayOrderUseCase::new(repo, payment_processor.clone());

        let order = create_uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![OrderItemInput {
                    product_id: String::from("P1"),
                    quantity: 1,
                }],
                discount_code: String::new(),
            })
            .unwrap();

        let err_user = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id.clone(),
                user_id: String::from("U02"),
                method: PaymentMethodKind::BankTransfer,
            })
            .unwrap_err();
        assert_eq!(err_user, OrderError::Forbidden);
        assert_eq!(*payment_processor.calls.lock().unwrap(), 0);

        pay_uc
            .execute(PayOrderCommand {
                order_id: order.id.clone(),
                user_id: String::from("U01"),
                method: PaymentMethodKind::BankTransfer,
            })
            .unwrap();

        let err_dup = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id,
                user_id: String::from("U01"),
                method: PaymentMethodKind::BankTransfer,
            })
            .unwrap_err();
        assert_eq!(
            err_dup,
            OrderError::OrderNotPayable {
                status: OrderStatus::Paid
            }
        );
        assert_eq!(*payment_processor.calls.lock().unwrap(), 1);
    }

    #[test]
    fn pay_order_reverts_to_pending_on_decline_and_allows_retry() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let payment_processor = Arc::new(FakePaymentProcessor::accepting());
        payment_processor
            .should_decline
            .store(true, Ordering::Relaxed);

        let create_uc = CreateOrderUseCase::new(repo.clone(), catalog);
        let pay_uc = PayOrderUseCase::new(repo.clone(), payment_processor.clone());

        let order = create_uc
            .execute(CreateOrderCommand {
                user_id: String::from("U01"),
                items: vec![OrderItemInput {
                    product_id: String::from("P1"),
                    quantity: 1,
                }],
                discount_code: String::new(),
            })
            .unwrap();

        let err = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id.clone(),
                user_id: String::from("U01"),
                method: PaymentMethodKind::Momo,
            })
            .unwrap_err();
        assert!(matches!(err, OrderError::PaymentDeclined(_)));
        assert_eq!(
            repo.find_by_id(&order.id).unwrap().unwrap().status,
            OrderStatus::PendingPayment
        );

        payment_processor
            .should_decline
            .store(false, Ordering::Relaxed);
        let retried = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id,
                user_id: String::from("U01"),
                method: PaymentMethodKind::BankTransfer,
            })
            .unwrap();
        assert_eq!(retried.order.status, OrderStatus::Paid);
    }
}
