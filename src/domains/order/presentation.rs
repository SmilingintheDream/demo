use std::sync::Arc;
use tonic::{Request, Response, Status};

use crate::proto::{
    self, CreateOrderRequest, CreateOrderResponse, GetOrderRequest, GetOrderResponse,
    PayOrderRequest, PayOrderResponse, order_service_server::OrderService,
};
use crate::shared::grpc_auth::{extract_user_id, require_scope};

use super::application::{
    CreateOrderCommand, CreateOrderUseCase, GetOrderUseCase, PayOrderCommand, PayOrderUseCase,
};
use super::domain::{
    Order, OrderError, OrderItemInput, OrderStatus, PaymentMethodKind, PaymentReceipt,
    PaymentReceiptStatus,
};

impl From<OrderError> for Status {
    fn from(err: OrderError) -> Self {
        let msg = err.to_string();
        match err {
            OrderError::EmptyItems
            | OrderError::InvalidQuantity
            | OrderError::InvalidUserId
            | OrderError::InvalidDiscountCode(_)
            | OrderError::InvalidPaymentInput(_) => Status::invalid_argument(msg),
            OrderError::ProductNotFound(_) | OrderError::OrderNotFound(_) => Status::not_found(msg),
            OrderError::Forbidden => Status::permission_denied(msg),
            OrderError::OutOfStock(_)
            | OrderError::DiscountMinSubtotalNotMet { .. }
            | OrderError::OrderNotPayable { .. }
            | OrderError::PaymentDeclined(_)
            | OrderError::PaymentNotSucceeded
            | OrderError::PaymentOrderMismatch
            | OrderError::PaymentAmountMismatch { .. }
            | OrderError::AmountOverflow => Status::failed_precondition(msg),
            OrderError::Internal(_) => Status::internal(msg),
        }
    }
}

fn method_from_proto(raw: i32) -> Result<PaymentMethodKind, Status> {
    match proto::PaymentMethod::try_from(raw) {
        Ok(proto::PaymentMethod::Momo) => Ok(PaymentMethodKind::Momo),
        Ok(proto::PaymentMethod::BankTransfer) => Ok(PaymentMethodKind::BankTransfer),
        _ => Err(Status::invalid_argument(
            "Phương thức thanh toán không hợp lệ",
        )),
    }
}

impl From<Order> for proto::Order {
    fn from(order: Order) -> Self {
        let status = match order.status {
            OrderStatus::PendingPayment | OrderStatus::Paying => {
                proto::OrderStatus::PendingPayment as i32
            }
            OrderStatus::Paid => proto::OrderStatus::Paid as i32,
            OrderStatus::Cancelled => proto::OrderStatus::Cancelled as i32,
        };

        let items = order
            .items
            .into_iter()
            .map(|i| proto::OrderItem {
                product_id: i.product_id,
                product_name: i.product_name,
                unit_price_vnd: i.unit_price_vnd,
                quantity: i.quantity,
            })
            .collect();

        proto::Order {
            id: order.id,
            user_id: order.user_id,
            items,
            subtotal_vnd: order.subtotal_vnd,
            discount_vnd: order.discount_vnd,
            total_vnd: order.total_vnd,
            status,
            payment_id: order.payment_id.unwrap_or_default(),
        }
    }
}

impl From<PaymentReceipt> for proto::Payment {
    fn from(receipt: PaymentReceipt) -> Self {
        let method = match receipt.method {
            PaymentMethodKind::Momo => proto::PaymentMethod::Momo as i32,
            PaymentMethodKind::BankTransfer => proto::PaymentMethod::BankTransfer as i32,
        };
        let status = match receipt.status {
            PaymentReceiptStatus::Succeeded => proto::PaymentStatus::Succeeded as i32,
            PaymentReceiptStatus::Failed => proto::PaymentStatus::Failed as i32,
        };

        proto::Payment {
            id: receipt.payment_id,
            order_id: receipt.order_id,
            user_id: receipt.user_id,
            amount_vnd: receipt.amount_vnd,
            method,
            status,
            provider_ref: receipt.provider_ref,
        }
    }
}

pub struct OrderGrpcHandler {
    create_uc: Arc<CreateOrderUseCase>,
    get_uc: Arc<GetOrderUseCase>,
    pay_uc: Arc<PayOrderUseCase>,
}

impl OrderGrpcHandler {
    pub fn new(
        create_uc: Arc<CreateOrderUseCase>,
        get_uc: Arc<GetOrderUseCase>,
        pay_uc: Arc<PayOrderUseCase>,
    ) -> Self {
        Self {
            create_uc,
            get_uc,
            pay_uc,
        }
    }
}

#[tonic::async_trait]
impl OrderService for OrderGrpcHandler {
    async fn create_order(
        &self,
        request: Request<CreateOrderRequest>,
    ) -> Result<Response<CreateOrderResponse>, Status> {
        require_scope(&request, "order:create")?;
        let user_id = extract_user_id(&request)?;

        let inner = request.into_inner();
        let items = inner
            .items
            .into_iter()
            .map(|i| OrderItemInput {
                product_id: i.product_id,
                quantity: i.quantity,
            })
            .collect();

        let order = self.create_uc.execute(CreateOrderCommand {
            user_id,
            items,
            discount_code: inner.discount_code,
        })?;

        Ok(Response::new(CreateOrderResponse {
            order: Some(order.into()),
        }))
    }

    async fn get_order(
        &self,
        request: Request<GetOrderRequest>,
    ) -> Result<Response<GetOrderResponse>, Status> {
        require_scope(&request, "order:read")?;
        let user_id = extract_user_id(&request)?;

        let id = request.into_inner().id;
        let order = self.get_uc.execute(&id, &user_id)?;

        Ok(Response::new(GetOrderResponse {
            order: Some(order.into()),
        }))
    }

    async fn pay_order(
        &self,
        request: Request<PayOrderRequest>,
    ) -> Result<Response<PayOrderResponse>, Status> {
        require_scope(&request, "order:pay")?;
        let user_id = extract_user_id(&request)?;

        let inner = request.into_inner();
        let method = method_from_proto(inner.method)?;

        let result = self.pay_uc.execute(PayOrderCommand {
            order_id: inner.order_id,
            user_id,
            method,
        })?;

        Ok(Response::new(PayOrderResponse {
            order: Some(result.order.into()),
            payment: Some(result.payment.into()),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::order::domain::{OrderRepository, PaymentProcessor, ProductCatalog};
    use crate::domains::order::infrastructure::{
        InMemoryOrderRepo, LocalPaymentAdapter, LocalProductCatalogAdapter,
    };
    use crate::domains::payment::application::ChargePaymentUseCase;
    use crate::domains::payment::domain::{PaymentGateway, PaymentRepository};
    use crate::domains::payment::infrastructure::{InMemoryPaymentRepo, MockPaymentGateway};
    use crate::domains::product::application::{ReleaseStockUseCase, ReserveStockUseCase};
    use crate::domains::product::domain::StockReserver;
    use crate::domains::product::infrastructure::InMemoryProductRepo;
    use crate::shared::auth::CallerIdentity;
    use crate::shared::grpc_auth::USER_ID_HEADER;
    use tonic::Code;

    fn build_handler() -> OrderGrpcHandler {
        let product_repo: Arc<dyn StockReserver> = Arc::new(InMemoryProductRepo::seeded_demo());
        let reserve_uc = Arc::new(ReserveStockUseCase::new(product_repo.clone()));
        let release_uc = Arc::new(ReleaseStockUseCase::new(product_repo));

        let payment_repo: Arc<dyn PaymentRepository> = Arc::new(InMemoryPaymentRepo::new());
        let payment_gateway: Arc<dyn PaymentGateway> = Arc::new(MockPaymentGateway);
        let charge_uc = Arc::new(ChargePaymentUseCase::new(payment_repo, payment_gateway));

        let order_repo: Arc<dyn OrderRepository> = Arc::new(InMemoryOrderRepo::new());
        let catalog: Arc<dyn ProductCatalog> =
            Arc::new(LocalProductCatalogAdapter::new(reserve_uc, release_uc));
        let payment: Arc<dyn PaymentProcessor> = Arc::new(LocalPaymentAdapter::new(charge_uc));

        OrderGrpcHandler::new(
            Arc::new(CreateOrderUseCase::new(order_repo.clone(), catalog)),
            Arc::new(GetOrderUseCase::new(order_repo.clone())),
            Arc::new(PayOrderUseCase::new(order_repo, payment)),
        )
    }

    #[tokio::test]
    async fn create_order_checks_scope() {
        let handler = build_handler();
        let mut req = Request::new(CreateOrderRequest {
            items: vec![proto::OrderItemInput {
                product_id: String::from("P1"),
                quantity: 1,
            }],
            discount_code: String::new(),
        });
        req.extensions_mut()
            .insert(CallerIdentity::new("notify-svc", &["email:send"]));
        req.metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let err = handler.create_order(req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }

    #[tokio::test]
    async fn create_and_pay_order_via_grpc_handler() {
        let handler = build_handler();
        let identity =
            CallerIdentity::new("entry-api", &["order:create", "order:read", "order:pay"]);

        let mut create_req = Request::new(CreateOrderRequest {
            items: vec![proto::OrderItemInput {
                product_id: String::from("P1"),
                quantity: 1,
            }],
            discount_code: String::from("VIP100K"),
        });
        create_req.extensions_mut().insert(identity.clone());
        create_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let created = handler
            .create_order(create_req)
            .await
            .unwrap()
            .into_inner()
            .order
            .unwrap();
        assert_eq!(created.discount_vnd, 100_000);
        assert_eq!(created.total_vnd, 1_400_000);

        let mut pay_req = Request::new(PayOrderRequest {
            order_id: created.id,
            method: proto::PaymentMethod::Momo as i32,
        });
        pay_req.extensions_mut().insert(identity);
        pay_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let paid = handler.pay_order(pay_req).await.unwrap().into_inner();
        assert_eq!(paid.order.unwrap().status, proto::OrderStatus::Paid as i32);
        assert_eq!(paid.payment.unwrap().amount_vnd, 1_400_000);
    }
}
