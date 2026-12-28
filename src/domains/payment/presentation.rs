use std::sync::Arc;
use tonic::{Request, Response, Status};

use crate::proto::{
    self, ChargeRequest, ChargeResponse, GetPaymentRequest, GetPaymentResponse,
    payment_service_server::PaymentService,
};
use crate::shared::grpc_auth::{extract_user_id, require_scope};

use super::application::{ChargePaymentCommand, ChargePaymentUseCase, GetPaymentUseCase};
use super::domain::{Payment, PaymentError, PaymentMethod, PaymentStatus};

fn map_payment_error(err: PaymentError) -> Status {
    let msg = err.to_string();
    match err {
        PaymentError::NotFound(_) => Status::not_found(msg),
        PaymentError::Forbidden => Status::permission_denied(msg),
        PaymentError::InvalidAmount
        | PaymentError::InvalidOrderId
        | PaymentError::InvalidUserId => Status::invalid_argument(msg),
        PaymentError::GatewayDeclined(_) => Status::failed_precondition(msg),
        PaymentError::Internal(_) => Status::internal(msg),
    }
}

fn method_from_proto(raw: i32) -> Result<PaymentMethod, Status> {
    match proto::PaymentMethod::try_from(raw) {
        Ok(proto::PaymentMethod::Momo) => Ok(PaymentMethod::Momo),
        Ok(proto::PaymentMethod::BankTransfer) => Ok(PaymentMethod::BankTransfer),
        _ => Err(Status::invalid_argument(
            "Phương thức thanh toán không hợp lệ",
        )),
    }
}

fn to_proto(payment: Payment) -> proto::Payment {
    let method = match payment.method {
        PaymentMethod::Momo => proto::PaymentMethod::Momo as i32,
        PaymentMethod::BankTransfer => proto::PaymentMethod::BankTransfer as i32,
    };
    let status = match payment.status {
        PaymentStatus::Succeeded => proto::PaymentStatus::Succeeded as i32,
        PaymentStatus::Failed => proto::PaymentStatus::Failed as i32,
    };

    proto::Payment {
        id: payment.id,
        order_id: payment.order_id,
        user_id: payment.user_id,
        amount_vnd: payment.amount_vnd,
        method,
        status,
        provider_ref: payment.provider_ref,
    }
}

pub struct PaymentGrpcHandler {
    charge_uc: Arc<ChargePaymentUseCase>,
    get_uc: Arc<GetPaymentUseCase>,
}

impl PaymentGrpcHandler {
    pub fn new(charge_uc: Arc<ChargePaymentUseCase>, get_uc: Arc<GetPaymentUseCase>) -> Self {
        Self { charge_uc, get_uc }
    }
}

#[tonic::async_trait]
impl PaymentService for PaymentGrpcHandler {
    async fn charge(
        &self,
        request: Request<ChargeRequest>,
    ) -> Result<Response<ChargeResponse>, Status> {
        require_scope(&request, "payment:charge")?;
        let user_id = extract_user_id(&request)?;

        let inner = request.into_inner();
        let method = method_from_proto(inner.method)?;

        let payment = self
            .charge_uc
            .execute(ChargePaymentCommand {
                order_id: inner.order_id,
                user_id,
                amount_vnd: inner.amount_vnd,
                method,
            })
            .map_err(map_payment_error)?;

        Ok(Response::new(ChargeResponse {
            payment: Some(to_proto(payment)),
        }))
    }

    async fn get_payment(
        &self,
        request: Request<GetPaymentRequest>,
    ) -> Result<Response<GetPaymentResponse>, Status> {
        require_scope(&request, "payment:read")?;
        let user_id = extract_user_id(&request)?;

        let id = request.into_inner().id;
        let payment = self
            .get_uc
            .execute(&id, &user_id)
            .map_err(map_payment_error)?;

        Ok(Response::new(GetPaymentResponse {
            payment: Some(to_proto(payment)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::payment::domain::{PaymentGateway, PaymentRepository};
    use crate::domains::payment::infrastructure::{InMemoryPaymentRepo, MockPaymentGateway};
    use crate::shared::auth::CallerIdentity;
    use crate::shared::grpc_auth::USER_ID_HEADER;
    use tonic::Code;

    fn build_handler() -> PaymentGrpcHandler {
        let repo: Arc<dyn PaymentRepository> = Arc::new(InMemoryPaymentRepo::new());
        let gateway: Arc<dyn PaymentGateway> = Arc::new(MockPaymentGateway);
        PaymentGrpcHandler::new(
            Arc::new(ChargePaymentUseCase::new(repo.clone(), gateway)),
            Arc::new(GetPaymentUseCase::new(repo)),
        )
    }

    #[tokio::test]
    async fn charge_denies_without_charge_scope() {
        let handler = build_handler();
        let mut req = Request::new(ChargeRequest {
            order_id: String::from("ORD-01"),
            amount_vnd: 500_000,
            method: proto::PaymentMethod::Momo as i32,
        });
        req.extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["payment:read"]));
        req.metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let err = handler.charge(req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }

    #[tokio::test]
    async fn charge_succeeds_and_attaches_user_id() {
        let handler = build_handler();
        let mut req = Request::new(ChargeRequest {
            order_id: String::from("ORD-01"),
            amount_vnd: 500_000,
            method: proto::PaymentMethod::Momo as i32,
        });
        req.extensions_mut()
            .insert(CallerIdentity::new("order-service", &["payment:charge"]));
        req.metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());

        let payment = handler
            .charge(req)
            .await
            .unwrap()
            .into_inner()
            .payment
            .unwrap();
        assert_eq!(payment.order_id, "ORD-01");
        assert_eq!(payment.user_id, "U01");
        assert_eq!(payment.status, proto::PaymentStatus::Succeeded as i32);
    }

    #[tokio::test]
    async fn get_payment_denies_wrong_user() {
        let handler = build_handler();

        let mut charge_req = Request::new(ChargeRequest {
            order_id: String::from("ORD-02"),
            amount_vnd: 300_000,
            method: proto::PaymentMethod::BankTransfer as i32,
        });
        charge_req
            .extensions_mut()
            .insert(CallerIdentity::new("order-service", &["payment:charge"]));
        charge_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U01".parse().unwrap());
        let saved = handler
            .charge(charge_req)
            .await
            .unwrap()
            .into_inner()
            .payment
            .unwrap();

        let mut get_req = Request::new(GetPaymentRequest { id: saved.id });
        get_req
            .extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["payment:read"]));
        get_req
            .metadata_mut()
            .insert(USER_ID_HEADER, "U02".parse().unwrap());

        let err = handler.get_payment(get_req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }
}
