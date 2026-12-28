use std::sync::Arc;

use super::domain::{
    CheckoutDomainService, DiscountPolicy, Order, OrderError, OrderItemInput, OrderRepository,
    PaymentMethodKind, PaymentProcessor, PaymentReceipt, ProductCatalog,
};

pub struct CreateOrderCommand {
    pub user_id: String,
    pub items: Vec<OrderItemInput>,
    pub discount_code: String,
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
        if cmd.items.is_empty() {
            return Err(OrderError::EmptyItems);
        }

        // Kiểm tra mã giảm giá và input trước khi chạm tới tồn kho
        let discount = DiscountPolicy::from_code(&cmd.discount_code)?;
        for item in &cmd.items {
            if item.product_id.trim().is_empty() {
                return Err(OrderError::ProductNotFound(String::new()));
            }
            if item.quantity == 0 {
                return Err(OrderError::InvalidQuantity);
            }
        }

        let mut reserved: Vec<(String, u32)> = Vec::with_capacity(cmd.items.len());
        let mut lines = Vec::with_capacity(cmd.items.len());

        for item in &cmd.items {
            match self.catalog.reserve_item(item.product_id.trim(), item.quantity) {
                Ok(snapshot) => {
                    reserved.push((snapshot.id.clone(), item.quantity));
                    lines.push((snapshot, item.quantity));
                }
                Err(err) => {
                    rollback_reserved(self.catalog.as_ref(), &reserved);
                    return Err(err);
                }
            }
        }

        let order_id = match self.order_repo.next_id() {
            Ok(id) => id,
            Err(err) => {
                rollback_reserved(self.catalog.as_ref(), &reserved);
                return Err(err);
            }
        };

        let order = match CheckoutDomainService::build_order(
            order_id,
            user_id.to_string(),
            &lines,
            discount,
        ) {
            Ok(order) => order,
            Err(err) => {
                rollback_reserved(self.catalog.as_ref(), &reserved);
                return Err(err);
            }
        };

        if let Err(err) = self.order_repo.save(&order) {
            rollback_reserved(self.catalog.as_ref(), &reserved);
            return Err(err);
        }

        Ok(order)
    }
}

fn rollback_reserved(catalog: &dyn ProductCatalog, reserved: &[(String, u32)]) {
    for (product_id, quantity) in reserved.iter().rev() {
        let _ = catalog.release_item(product_id, *quantity);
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
        let mut order = self
            .order_repo
            .find_by_id(order_id)?
            .ok_or_else(|| OrderError::OrderNotFound(order_id.to_string()))?;

        order.ensure_owner(&cmd.user_id)?;
        order.ensure_payable()?;

        // Lưu ý production: bước kiểm tra -> thu tiền -> lưu thường đi kèm transaction / idempotency key
        let receipt = self.payment_processor.charge(
            &order.id,
            &order.user_id,
            order.total_vnd,
            cmd.method,
        )?;

        CheckoutDomainService::settle_order(&mut order, &receipt)?;
        self.order_repo.save(&order)?;

        Ok(PayOrderResult {
            order,
            payment: receipt,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::order::domain::{OrderStatus, PaymentReceiptStatus, ProductSnapshot};
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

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
                        price_vnd: 2_000_000,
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
                        quantity: 5, // vượt tồn kho 1
                    },
                ],
                discount_code: String::new(),
            })
            .unwrap_err();

        assert!(matches!(err, OrderError::OutOfStock(_)));
        assert_eq!(catalog.stock_of("P1"), 5); // đã hoàn lại tồn kho P1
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
    fn create_order_and_pay_order_full_flow() {
        let repo = Arc::new(FakeOrderRepo::new());
        let catalog = Arc::new(FakeProductCatalog::seeded());
        let payment_processor = Arc::new(FakePaymentProcessor {
            calls: Mutex::new(0),
        });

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
        let payment_processor = Arc::new(FakePaymentProcessor {
            calls: Mutex::new(0),
        });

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
            .err()
            .unwrap();
        assert_eq!(err_user, OrderError::Forbidden);
        assert_eq!(*payment_processor.calls.lock().unwrap(), 0);

        pay_uc
            .execute(PayOrderCommand {
                order_id: order.id.clone(),
                user_id: String::from("U01"),
                method: PaymentMethodKind::BankTransfer,
            })
            .ok()
            .unwrap();

        let err_dup = pay_uc
            .execute(PayOrderCommand {
                order_id: order.id,
                user_id: String::from("U01"),
                method: PaymentMethodKind::BankTransfer,
            })
            .err()
            .unwrap();
        assert_eq!(
            err_dup,
            OrderError::OrderNotPayable {
                status: OrderStatus::Paid
            }
        );
        assert_eq!(*payment_processor.calls.lock().unwrap(), 1);
    }
}