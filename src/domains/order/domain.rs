use thiserror::Error;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderStatus {
    PendingPayment,
    Paying,
    Paid,
    Cancelled,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentMethodKind {
    Momo,
    BankTransfer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PaymentReceiptStatus {
    Succeeded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProductSnapshot {
    pub id: String,
    pub name: String,
    pub price_vnd: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderItemInput {
    pub product_id: String,
    pub quantity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OrderItem {
    pub product_id: String,
    pub product_name: String,
    pub unit_price_vnd: u64,
    pub quantity: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaymentReceipt {
    pub payment_id: String,
    pub order_id: String,
    pub user_id: String,
    pub amount_vnd: u64,
    pub method: PaymentMethodKind,
    pub status: PaymentReceiptStatus,
    pub provider_ref: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Order {
    pub id: String,
    pub user_id: String,
    pub items: Vec<OrderItem>,
    pub subtotal_vnd: u64,
    pub discount_vnd: u64,
    pub total_vnd: u64,
    pub status: OrderStatus,
    pub payment_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiscountPolicy {
    None,
    Percent(u64),
    FixedAmount(u64),
    FixedWithMin { amount: u64, min_subtotal: u64 },
}

impl DiscountPolicy {
    pub fn from_code(code: &str) -> Result<Self, OrderError> {
        let normalized = code.trim().to_ascii_uppercase();
        match normalized.as_str() {
            "" => Ok(Self::None),
            "SALE10" => Ok(Self::Percent(10)),
            "SALE20" => Ok(Self::Percent(20)),
            "FLAT50K" => Ok(Self::FixedAmount(50_000)),
            "VIP100K" => Ok(Self::FixedWithMin {
                amount: 100_000,
                min_subtotal: 1_000_000,
            }),
            _ => Err(OrderError::InvalidDiscountCode(code.trim().to_string())),
        }
    }

    pub fn calculate_discount(&self, subtotal_vnd: u64) -> Result<u64, OrderError> {
        match self {
            Self::None => Ok(0),
            Self::Percent(pct) => Ok(((subtotal_vnd as u128 * (*pct as u128)) / 100) as u64),
            Self::FixedAmount(amount) => Ok((*amount).min(subtotal_vnd)),
            Self::FixedWithMin {
                amount,
                min_subtotal,
            } => {
                if subtotal_vnd < *min_subtotal {
                    return Err(OrderError::DiscountMinSubtotalNotMet {
                        min_subtotal: *min_subtotal,
                        actual_subtotal: subtotal_vnd,
                    });
                }
                Ok((*amount).min(subtotal_vnd))
            }
        }
    }
}

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum OrderError {
    #[error("Đơn hàng phải có ít nhất 1 sản phẩm")]
    EmptyItems,

    #[error("Số lượng sản phẩm phải lớn hơn 0")]
    InvalidQuantity,

    #[error("Mã người dùng không được để trống")]
    InvalidUserId,

    #[error("Mã giảm giá '{0}' không hợp lệ (hỗ trợ: SALE10, SALE20, FLAT50K, VIP100K)")]
    InvalidDiscountCode(String),

    #[error(
        "Mã giảm giá yêu cầu tạm tính tối thiểu {min_subtotal}đ (hiện tại: {actual_subtotal}đ)"
    )]
    DiscountMinSubtotalNotMet {
        min_subtotal: u64,
        actual_subtotal: u64,
    },

    #[error("Không tìm thấy sản phẩm '{0}'")]
    ProductNotFound(String),

    #[error("{0}")]
    OutOfStock(String),

    #[error("Không tìm thấy đơn hàng '{0}'")]
    OrderNotFound(String),

    #[error("Không có quyền thao tác trên đơn hàng này")]
    Forbidden,

    #[error("Đơn hàng đang ở trạng thái {status:?}, không thể thanh toán")]
    OrderNotPayable { status: OrderStatus },

    #[error("Thông tin thanh toán không hợp lệ: {0}")]
    InvalidPaymentInput(String),

    #[error("Thanh toán bị từ chối: {0}")]
    PaymentDeclined(String),

    #[error("Giao dịch thanh toán chưa thành công")]
    PaymentNotSucceeded,

    #[error("Biên lai thanh toán không khớp mã đơn hàng")]
    PaymentOrderMismatch,

    #[error("Số tiền thanh toán không khớp (cần {expected}đ, nhận {actual}đ)")]
    PaymentAmountMismatch { expected: u64, actual: u64 },

    #[error("Tổng tiền đơn hàng vượt giới hạn tính toán")]
    AmountOverflow,

    #[error("Lỗi nội bộ đơn hàng: {0}")]
    Internal(String),
}

impl Order {
    pub fn ensure_owner(&self, requester_user_id: &str) -> Result<(), OrderError> {
        if self.user_id != requester_user_id.trim() {
            return Err(OrderError::Forbidden);
        }
        Ok(())
    }

    pub fn ensure_payable(&self) -> Result<(), OrderError> {
        if self.status != OrderStatus::PendingPayment {
            return Err(OrderError::OrderNotPayable {
                status: self.status,
            });
        }
        Ok(())
    }

    pub fn begin_payment(&mut self) -> Result<(), OrderError> {
        self.ensure_payable()?;
        self.status = OrderStatus::Paying;
        Ok(())
    }

    pub fn abort_payment(&mut self) {
        if self.status == OrderStatus::Paying {
            self.status = OrderStatus::PendingPayment;
        }
    }

    fn ensure_settleable(&self) -> Result<(), OrderError> {
        if !matches!(
            self.status,
            OrderStatus::PendingPayment | OrderStatus::Paying
        ) {
            return Err(OrderError::OrderNotPayable {
                status: self.status,
            });
        }
        Ok(())
    }

    pub fn mark_paid(&mut self, payment_id: String) -> Result<(), OrderError> {
        self.ensure_settleable()?;
        self.status = OrderStatus::Paid;
        self.payment_id = Some(payment_id);
        Ok(())
    }
}

pub struct CheckoutDomainService;

impl CheckoutDomainService {
    pub fn build_order(
        order_id: String,
        user_id: String,
        lines: &[(ProductSnapshot, u32)],
        discount: DiscountPolicy,
    ) -> Result<Order, OrderError> {
        let clean_user_id = user_id.trim();
        if clean_user_id.is_empty() {
            return Err(OrderError::InvalidUserId);
        }
        if lines.is_empty() {
            return Err(OrderError::EmptyItems);
        }

        let mut items = Vec::with_capacity(lines.len());
        let mut subtotal_vnd: u64 = 0;

        for (product, quantity) in lines {
            if *quantity == 0 {
                return Err(OrderError::InvalidQuantity);
            }

            let line_total = product
                .price_vnd
                .checked_mul(*quantity as u64)
                .ok_or(OrderError::AmountOverflow)?;
            subtotal_vnd = subtotal_vnd
                .checked_add(line_total)
                .ok_or(OrderError::AmountOverflow)?;

            items.push(OrderItem {
                product_id: product.id.clone(),
                product_name: product.name.clone(),
                unit_price_vnd: product.price_vnd,
                quantity: *quantity,
            });
        }

        let discount_vnd = discount.calculate_discount(subtotal_vnd)?;
        let total_vnd = subtotal_vnd.saturating_sub(discount_vnd);

        Ok(Order {
            id: order_id,
            user_id: clean_user_id.to_string(),
            items,
            subtotal_vnd,
            discount_vnd,
            total_vnd,
            status: OrderStatus::PendingPayment,
            payment_id: None,
        })
    }

    pub fn settle_order(order: &mut Order, receipt: &PaymentReceipt) -> Result<(), OrderError> {
        order.ensure_settleable()?;

        if receipt.status != PaymentReceiptStatus::Succeeded {
            return Err(OrderError::PaymentNotSucceeded);
        }
        if receipt.order_id != order.id {
            return Err(OrderError::PaymentOrderMismatch);
        }
        if receipt.user_id != order.user_id {
            return Err(OrderError::Forbidden);
        }
        if receipt.amount_vnd != order.total_vnd {
            return Err(OrderError::PaymentAmountMismatch {
                expected: order.total_vnd,
                actual: receipt.amount_vnd,
            });
        }

        order.mark_paid(receipt.payment_id.clone())
    }
}

pub trait OrderRepository: Send + Sync {
    fn next_id(&self) -> Result<String, OrderError>;
    fn save(&self, order: &Order) -> Result<(), OrderError>;
    fn find_by_id(&self, id: &str) -> Result<Option<Order>, OrderError>;
    fn begin_payment(&self, id: &str, requester_user_id: &str) -> Result<Order, OrderError>;
    fn abort_payment(&self, id: &str) -> Result<(), OrderError>;
}

pub trait ProductCatalog: Send + Sync {
    fn reserve_item(&self, product_id: &str, quantity: u32) -> Result<ProductSnapshot, OrderError>;
    fn release_item(&self, product_id: &str, quantity: u32) -> Result<(), OrderError>;
}

pub trait PaymentProcessor: Send + Sync {
    fn charge(
        &self,
        order_id: &str,
        user_id: &str,
        amount_vnd: u64,
        method: PaymentMethodKind,
    ) -> Result<PaymentReceipt, OrderError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_order_applies_percent_and_fixed_discounts() {
        let lines = vec![
            (
                ProductSnapshot {
                    id: String::from("P1"),
                    name: String::from("Bàn phím"),
                    price_vnd: 1_500_000,
                },
                1,
            ),
            (
                ProductSnapshot {
                    id: String::from("P2"),
                    name: String::from("Chuột"),
                    price_vnd: 750_000,
                },
                2,
            ),
        ];

        let order_pct = CheckoutDomainService::build_order(
            String::from("ORD-1"),
            String::from("U01"),
            &lines,
            DiscountPolicy::Percent(10),
        )
        .unwrap();
        assert_eq!(order_pct.subtotal_vnd, 3_000_000);
        assert_eq!(order_pct.discount_vnd, 300_000);
        assert_eq!(order_pct.total_vnd, 2_700_000);

        let order_flat = CheckoutDomainService::build_order(
            String::from("ORD-2"),
            String::from("U01"),
            &lines,
            DiscountPolicy::FixedAmount(50_000),
        )
        .unwrap();
        assert_eq!(order_flat.discount_vnd, 50_000);
        assert_eq!(order_flat.total_vnd, 2_950_000);
    }

    #[test]
    fn build_order_clamps_fixed_discount_to_subtotal() {
        let lines = vec![(
            ProductSnapshot {
                id: String::from("P1"),
                name: String::from("Cáp USB"),
                price_vnd: 30_000,
            },
            1,
        )];

        let order = CheckoutDomainService::build_order(
            String::from("ORD-3"),
            String::from("U01"),
            &lines,
            DiscountPolicy::FixedAmount(50_000),
        )
        .unwrap();
        assert_eq!(order.discount_vnd, 30_000);
        assert_eq!(order.total_vnd, 0);
    }

    #[test]
    fn discount_code_validation_is_case_insensitive_and_rejects_unknown() {
        assert_eq!(DiscountPolicy::from_code(""), Ok(DiscountPolicy::None));
        assert_eq!(
            DiscountPolicy::from_code("  sale10 "),
            Ok(DiscountPolicy::Percent(10))
        );
        assert_eq!(
            DiscountPolicy::from_code("flat50k"),
            Ok(DiscountPolicy::FixedAmount(50_000))
        );
        assert_eq!(
            DiscountPolicy::from_code("FAKE99"),
            Err(OrderError::InvalidDiscountCode(String::from("FAKE99")))
        );
    }

    #[test]
    fn sale20_code_parses_and_calculates_discount() {
        let policy = DiscountPolicy::from_code("  sale20 ").unwrap();
        assert_eq!(policy, DiscountPolicy::Percent(20));
        assert_eq!(policy.calculate_discount(1_000_000), Ok(200_000));
    }

    #[test]
    fn vip100k_rejects_when_subtotal_below_minimum() {
        let policy = DiscountPolicy::from_code("  vip100k ").unwrap();
        let res = policy.calculate_discount(999_999);

        assert_eq!(
            res,
            Err(OrderError::DiscountMinSubtotalNotMet {
                min_subtotal: 1_000_000,
                actual_subtotal: 999_999,
            })
        );
    }

    #[test]
    fn vip100k_applies_at_exact_minimum_subtotal() {
        let policy = DiscountPolicy::from_code("VIP100K").unwrap();
        let lines = vec![(
            ProductSnapshot {
                id: String::from("P1"),
                name: String::from("Bàn phím"),
                price_vnd: 1_000_000,
            },
            1,
        )];

        let order = CheckoutDomainService::build_order(
            String::from("ORD-VIP"),
            String::from("U01"),
            &lines,
            policy,
        )
        .unwrap();

        assert_eq!(order.discount_vnd, 100_000);
        assert_eq!(order.total_vnd, 900_000);
    }

    #[test]
    fn settle_order_rejects_mismatch_and_prevents_double_pay() {
        let lines = vec![(
            ProductSnapshot {
                id: String::from("P1"),
                name: String::from("Tai nghe"),
                price_vnd: 500_000,
            },
            1,
        )];
        let mut order = CheckoutDomainService::build_order(
            String::from("ORD-4"),
            String::from("U01"),
            &lines,
            DiscountPolicy::None,
        )
        .unwrap();

        let wrong_amount = PaymentReceipt {
            payment_id: String::from("PAY-1"),
            order_id: String::from("ORD-4"),
            user_id: String::from("U01"),
            amount_vnd: 400_000,
            method: PaymentMethodKind::Momo,
            status: PaymentReceiptStatus::Succeeded,
            provider_ref: String::from("MOMO-1"),
        };
        assert_eq!(
            CheckoutDomainService::settle_order(&mut order, &wrong_amount),
            Err(OrderError::PaymentAmountMismatch {
                expected: 500_000,
                actual: 400_000,
            })
        );
        assert_eq!(order.status, OrderStatus::PendingPayment);

        let valid = PaymentReceipt {
            amount_vnd: 500_000,
            ..wrong_amount
        };
        CheckoutDomainService::settle_order(&mut order, &valid).unwrap();
        assert_eq!(order.status, OrderStatus::Paid);
        assert_eq!(order.payment_id.as_deref(), Some("PAY-1"));

        assert_eq!(
            CheckoutDomainService::settle_order(&mut order, &valid),
            Err(OrderError::OrderNotPayable {
                status: OrderStatus::Paid
            })
        );
    }

    #[test]
    fn order_payment_lock_transitions_and_reverts() {
        let lines = vec![(
            ProductSnapshot {
                id: String::from("P1"),
                name: String::from("Chuột"),
                price_vnd: 200_000,
            },
            1,
        )];
        let mut order = CheckoutDomainService::build_order(
            String::from("ORD-5"),
            String::from("U01"),
            &lines,
            DiscountPolicy::None,
        )
        .unwrap();

        order.begin_payment().unwrap();
        assert_eq!(order.status, OrderStatus::Paying);
        assert_eq!(
            order.begin_payment(),
            Err(OrderError::OrderNotPayable {
                status: OrderStatus::Paying
            })
        );

        order.abort_payment();
        assert_eq!(order.status, OrderStatus::PendingPayment);
    }
}
