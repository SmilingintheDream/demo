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

fn map_order_error(err: OrderError) -> Status {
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
        | OrderError::OrderNotPayable { .. }
        | OrderError::PaymentDeclined(_)
        | OrderError::PaymentNotSucceeded
        | OrderError::PaymentOrderMismatch
        | OrderError::PaymentAmountMismatch { .. }
        | OrderError::DiscountMinSubtotalNotMet { .. }
        | OrderError::AmountOverflow => Status::failed_precondition(msg),
        OrderError::Internal(_) => Status::internal(msg),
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

fn order_to_proto(order: Order) -> proto::Order {
    let status = match order.status {
        OrderStatus::PendingPayment => proto::OrderStatus::PendingPayment as i32,
        OrderStatus::Paid => proto::OrderStatus::Paid as i32,
        OrderStatus::Cancelled => proto::OrderStatus::Cancelled as i32,
    };

    let items = order
        .items
        .into_iter()
        .map(|item| proto::OrderItem {
            product_id: item.product_id,
            product_name: item.product_name,
            unit_price_vnd: item.unit_price_vnd,
            quantity: item.quantity,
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

fn payment_to_proto(receipt: PaymentReceipt) -> proto::Payment {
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

        let order = self
            .create_uc
            .execute(CreateOrderCommand {
                user_id,
                items,
                discount_code: inner.discount_code,
            })
            .map_err(map_order_error)?;

        Ok(Response::new(CreateOrderResponse {
            order: Some(order_to_proto(order)),
        }))
    }

    async fn get_order(
        &self,
        request: Request<GetOrderRequest>,
    ) -> Result<Response<GetOrderResponse>, Status> {
        require_scope(&request, "order:read")?;
        let user_id = extract_user_id(&request)?;

        let id = request.into_inner().id;
        let order = self
            .get_uc
            .execute(&id, &user_id)
            .map_err(map_order_error)?;

        Ok(Response::new(GetOrderResponse {
            order: Some(order_to_proto(order)),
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

        let result = self
            .pay_uc
            .execute(PayOrderCommand {
                order_id: inner.order_id,
                user_id,
                method,
            })
            .map_err(map_order_error)?;

        Ok(Response::new(PayOrderResponse {
            order: Some(order_to_proto(result.order)),
            payment: Some(payment_to_proto(result.payment)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::order::infrastructure::{
        InMemoryOrderRepo, LocalPaymentAdapter, LocalProductCatalogAdapter,
    };
    use crate::domains::payment::application::ChargePaymentUseCase;
    use crate::domains::payment::domain::{PaymentGateway, PaymentRepository};
    use crate::domains::payment::infrastructure::{InMemoryPaymentRepo, MockPaymentGateway};
    use crate::domains::product::application::{ReleaseStockUseCase, ReserveStockUseCase};
    use crate::domains::product::domain::{ProductReader, StockReserver};
    use crate::domains::product::infrastructure::InMemoryProductRepo;
    use crate::shared::auth::CallerIdentity;
    use crate::shared::grpc_auth::USER_ID_HEADER;
    use tonic::Code;

    fn build_handler() -> (OrderGrpcHandler, Arc<dyn ProductReader>) {
        let product_repo = Arc::new(InMemoryProductRepo::seeded_demo());
        let product_reader: Arc<dyn ProductReader> = product_repo.clone();
        let stock_reserver: Arc<dyn StockReserver> = product_repo;

        let reserve_uc = Arc::new(ReserveStockUseCase::new(stock_reserver.clone()));
        let release_uc = Arc::new(ReleaseStockUseCase::new(stock_reserver));

        let payment_repo: Arc<dyn PaymentRepository> = Arc::new(InMemoryPaymentRepo::new());
        let payment_gateway: Arc<dyn PaymentGateway> = Arc::new(MockPaymentGateway);
        let charge_uc = Arc::new(ChargePaymentUseCase::new(payment_repo, payment_gateway));

        let order_repo = Arc::new(InMemoryOrderRepo::new());
        let catalog = Arc::new(LocalProductCatalogAdapter::new(reserve_uc, release_uc));
        let payment_processor = Arc::new(LocalPaymentAdapter::new(charge_uc));

        let handler = OrderGrpcHandler::new(
            Arc::new(CreateOrderUseCase::new(order_repo.clone(), catalog)),
            Arc::new(GetOrderUseCase::new(order_repo.clone())),
            Arc::new(PayOrderUseCase::new(order_repo, payment_processor)),
        );

        (handler, product_reader)
    }

    #[tokio::test]
    async fn create_order_checks_scope() {
        let (handler, _) = build_handler();
        let mut req = Request::new(CreateOrderRequest {
            items: vec![proto::OrderItemInput {
                product_id: String::from("P1"),
                quantity: 1,
            }],
            discount_code: String::new(),
        });
        req.extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["product:read"]));
        req.metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let err = handler.create_order(req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }

    #[tokio::test]
    async fn create_and_pay_order_via_grpc_handler() {
        let (handler, product_reader) = build_handler();

        let mut create_req = Request::new(CreateOrderRequest {
            items: vec![proto::OrderItemInput {
                product_id: String::from("P1"),
                quantity: 1,
            }],
            discount_code: String::from("SALE10"),
        });
        create_req
            .extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["order:create"]));
        create_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let order = handler
            .create_order(create_req)
            .await
            .unwrap()
            .into_inner()
            .order
            .unwrap();
        assert_eq!(order.subtotal_vnd, 1_500_000);
        assert_eq!(order.discount_vnd, 150_000);
        assert_eq!(order.total_vnd, 1_350_000);
        assert_eq!(order.status, proto::OrderStatus::PendingPayment as i32);
        assert_eq!(product_reader.find_by_id("P1").unwrap().unwrap().stock, 9);

        let mut pay_req = Request::new(PayOrderRequest {
            order_id: order.id.clone(),
            method: proto::PaymentMethod::Momo as i32,
        });
        pay_req
            .extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["order:pay"]));
        pay_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let pay_res = handler.pay_order(pay_req).await.unwrap().into_inner();
        let paid_order = pay_res.order.unwrap();
        let payment = pay_res.payment.unwrap();
        assert_eq!(paid_order.status, proto::OrderStatus::Paid as i32);
        assert_eq!(paid_order.payment_id, payment.id);
        assert_eq!(payment.amount_vnd, 1_350_000);
        assert_eq!(payment.status, proto::PaymentStatus::Succeeded as i32);

        // Thanh toán lặp lại cùng đơn phải bị chặn
        let mut dup_req = Request::new(PayOrderRequest {
            order_id: order.id,
            method: proto::PaymentMethod::Momo as i32,
        });
        dup_req
            .extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["order:pay"]));
        dup_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let err = handler.pay_order(dup_req).await.unwrap_err();
        assert_eq!(err.code(), Code::FailedPrecondition);
    }
}