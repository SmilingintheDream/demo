use std::sync::Arc;

use super::domain::{
    Payment, PaymentError, PaymentGateway, PaymentMethod, PaymentRepository, PaymentStatus,
};

pub struct ChargePaymentCommand {
    pub order_id: String,
    pub user_id: String,
    pub amount_vnd: u64,
    pub method: PaymentMethod,
}

pub struct ChargePaymentUseCase {
    repo: Arc<dyn PaymentRepository>,
    gateway: Arc<dyn PaymentGateway>,
}

impl ChargePaymentUseCase {
    pub fn new(repo: Arc<dyn PaymentRepository>, gateway: Arc<dyn PaymentGateway>) -> Self {
        Self { repo, gateway }
    }

    pub fn execute(&self, cmd: ChargePaymentCommand) -> Result<Payment, PaymentError> {
        let order_id = cmd.order_id.trim();
        let user_id = cmd.user_id.trim();
        Payment::validate_charge_input(order_id, user_id, cmd.amount_vnd)?;

        let id = self.repo.next_id()?;
        match self.gateway.charge(order_id, cmd.amount_vnd, cmd.method) {
            Ok(provider_ref) => {
                let payment = Payment {
                    id,
                    order_id: order_id.to_string(),
                    user_id: user_id.to_string(),
                    amount_vnd: cmd.amount_vnd,
                    method: cmd.method,
                    status: PaymentStatus::Succeeded,
                    provider_ref,
                };
                self.repo.save(&payment)?;
                Ok(payment)
            }
            Err(err) => {
                let failed = Payment {
                    id,
                    order_id: order_id.to_string(),
                    user_id: user_id.to_string(),
                    amount_vnd: cmd.amount_vnd,
                    method: cmd.method,
                    status: PaymentStatus::Failed,
                    provider_ref: String::new(),
                };
                self.repo.save(&failed)?;
                Err(err)
            }
        }
    }
}

pub struct GetPaymentUseCase {
    repo: Arc<dyn PaymentRepository>,
}

impl GetPaymentUseCase {
    pub fn new(repo: Arc<dyn PaymentRepository>) -> Self {
        Self { repo }
    }

    pub fn execute(&self, id: &str, requester_user_id: &str) -> Result<Payment, PaymentError> {
        let clean_id = id.trim();
        let payment = self
            .repo
            .find_by_id(clean_id)?
            .ok_or_else(|| PaymentError::NotFound(clean_id.to_string()))?;

        if payment.user_id != requester_user_id.trim() {
            return Err(PaymentError::Forbidden);
        }

        Ok(payment)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct FakePaymentRepo {
        items: Mutex<HashMap<String, Payment>>,
        seq: AtomicU64,
    }

    impl FakePaymentRepo {
        fn new() -> Self {
            Self {
                items: Mutex::new(HashMap::new()),
                seq: AtomicU64::new(1),
            }
        }
    }

    impl PaymentRepository for FakePaymentRepo {
        fn next_id(&self) -> Result<String, PaymentError> {
            let n = self.seq.fetch_add(1, Ordering::Relaxed);
            Ok(format!("PAY-TEST-{n}"))
        }

        fn save(&self, payment: &Payment) -> Result<(), PaymentError> {
            self.items
                .lock()
                .unwrap()
                .insert(payment.id.clone(), payment.clone());
            Ok(())
        }

        fn find_by_id(&self, id: &str) -> Result<Option<Payment>, PaymentError> {
            Ok(self.items.lock().unwrap().get(id).cloned())
        }
    }

    struct FakeGateway {
        should_decline: bool,
        calls: Mutex<u32>,
    }

    impl PaymentGateway for FakeGateway {
        fn charge(
            &self,
            order_id: &str,
            _amount_vnd: u64,
            _method: PaymentMethod,
        ) -> Result<String, PaymentError> {
            *self.calls.lock().unwrap() += 1;
            if self.should_decline {
                Err(PaymentError::GatewayDeclined(String::from("Vượt hạn mức")))
            } else {
                Ok(format!("REF-{order_id}"))
            }
        }
    }

    #[test]
    fn charge_saves_succeeded_payment() {
        let repo = Arc::new(FakePaymentRepo::new());
        let gateway = Arc::new(FakeGateway {
            should_decline: false,
            calls: Mutex::new(0),
        });
        let uc = ChargePaymentUseCase::new(repo.clone(), gateway);

        let payment = uc
            .execute(ChargePaymentCommand {
                order_id: String::from("ORD-1"),
                user_id: String::from("U01"),
                amount_vnd: 250_000,
                method: PaymentMethod::Momo,
            })
            .unwrap();

        assert_eq!(payment.status, PaymentStatus::Succeeded);
        assert_eq!(payment.provider_ref, "REF-ORD-1");
        assert!(repo.find_by_id(&payment.id).unwrap().is_some());
    }

    #[test]
    fn charge_declined_saves_failed_record_and_returns_err() {
        let repo = Arc::new(FakePaymentRepo::new());
        let gateway = Arc::new(FakeGateway {
            should_decline: true,
            calls: Mutex::new(0),
        });
        let uc = ChargePaymentUseCase::new(repo.clone(), gateway);

        let err = uc
            .execute(ChargePaymentCommand {
                order_id: String::from("ORD-2"),
                user_id: String::from("U01"),
                amount_vnd: 999_000,
                method: PaymentMethod::Momo,
            })
            .unwrap_err();

        assert!(matches!(err, PaymentError::GatewayDeclined(_)));
        let saved = repo.find_by_id("PAY-TEST-1").unwrap().unwrap();
        assert_eq!(saved.status, PaymentStatus::Failed);
    }

    #[test]
    fn charge_rejects_zero_amount_before_calling_gateway() {
        let repo = Arc::new(FakePaymentRepo::new());
        let gateway = Arc::new(FakeGateway {
            should_decline: false,
            calls: Mutex::new(0),
        });
        let uc = ChargePaymentUseCase::new(repo, gateway.clone());

        let err = uc
            .execute(ChargePaymentCommand {
                order_id: String::from("ORD-3"),
                user_id: String::from("U01"),
                amount_vnd: 0,
                method: PaymentMethod::BankTransfer,
            })
            .unwrap_err();

        assert_eq!(err, PaymentError::InvalidAmount);
        assert_eq!(*gateway.calls.lock().unwrap(), 0);
    }

    #[test]
    fn get_payment_denies_different_user() {
        let repo = Arc::new(FakePaymentRepo::new());
        let gateway = Arc::new(FakeGateway {
            should_decline: false,
            calls: Mutex::new(0),
        });
        let charge_uc = ChargePaymentUseCase::new(repo.clone(), gateway);
        let get_uc = GetPaymentUseCase::new(repo);

        let saved = charge_uc
            .execute(ChargePaymentCommand {
                order_id: String::from("ORD-4"),
                user_id: String::from("U01"),
                amount_vnd: 100_000,
                method: PaymentMethod::BankTransfer,
            })
            .unwrap();

        assert_eq!(
            get_uc.execute(&saved.id, "U02"),
            Err(PaymentError::Forbidden)
        );
        assert_eq!(get_uc.execute(&saved.id, "U01").unwrap(), saved);
    }
}
