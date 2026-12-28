use std::time::Duration;

use axum::extract::{Extension, Path, Request, State};
use axum::http::StatusCode;
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use tonic::service::interceptor::InterceptedService;
use tonic::transport::{Channel, Endpoint};
use tonic::{Code, Status};

use shop_demo::proto::{
    self, CreateOrderRequest, GetOrderRequest, GetPaymentRequest, GetProductRequest,
    ListProductsRequest, PayOrderRequest, order_service_client::OrderServiceClient,
    payment_service_client::PaymentServiceClient, product_service_client::ProductServiceClient,
};
use shop_demo::shared::grpc_auth::{BearerTokenInterceptor, attach_user_id};
use shop_demo::shared::{env_or_default, env_secret_or_dev_default, shutdown_signal};

const DEFAULT_HTTP_ADDR: &str = "127.0.0.1:3000";
const DEFAULT_GRPC_URL: &str = "http://127.0.0.1:50051";
const DEFAULT_DEV_ENTRY_TOKEN: &str = "dev_entry_token_999";
const GRPC_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);
const GRPC_REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

type GrpcClientChannel = InterceptedService<Channel, BearerTokenInterceptor>;

#[derive(Clone)]
struct AppState {
    product_client: ProductServiceClient<GrpcClientChannel>,
    order_client: OrderServiceClient<GrpcClientChannel>,
    payment_client: PaymentServiceClient<GrpcClientChannel>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct AuthenticatedUser {
    user_id: String,
}

#[derive(Serialize)]
struct HealthDto {
    status: &'static str,
}

#[derive(Serialize)]
struct ErrorDto {
    error: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ProductDto {
    id: String,
    name: String,
    price_vnd: u64,
    stock: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OrderItemInputDto {
    product_id: String,
    quantity: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateOrderHttpRequest {
    items: Vec<OrderItemInputDto>,
    #[serde(default)]
    discount_code: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderItemDto {
    product_id: String,
    product_name: String,
    unit_price_vnd: u64,
    quantity: u32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct OrderDto {
    id: String,
    user_id: String,
    items: Vec<OrderItemDto>,
    subtotal_vnd: u64,
    discount_vnd: u64,
    total_vnd: u64,
    status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    payment_id: Option<String>,
}

#[derive(Deserialize)]
struct PayOrderHttpRequest {
    method: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PaymentDto {
    id: String,
    order_id: String,
    user_id: String,
    amount_vnd: u64,
    method: &'static str,
    status: &'static str,
    provider_ref: String,
}

#[derive(Serialize)]
struct PayOrderHttpResponse {
    order: OrderDto,
    payment: PaymentDto,
}

#[derive(Debug, PartialEq, Eq)]
struct ApiError {
    status: StatusCode,
    message: String,
}

impl ApiError {
    fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorDto {
                error: self.message,
            }),
        )
            .into_response()
    }
}

impl From<Status> for ApiError {
    fn from(err: Status) -> Self {
        let status = match err.code() {
            Code::InvalidArgument => StatusCode::BAD_REQUEST,
            Code::Unauthenticated => StatusCode::UNAUTHORIZED,
            Code::PermissionDenied => StatusCode::FORBIDDEN,
            Code::NotFound => StatusCode::NOT_FOUND,
            Code::FailedPrecondition => StatusCode::UNPROCESSABLE_ENTITY,
            Code::Unavailable => StatusCode::SERVICE_UNAVAILABLE,
            Code::DeadlineExceeded => StatusCode::GATEWAY_TIMEOUT,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError::new(status, err.message())
    }
}

impl From<proto::Product> for ProductDto {
    fn from(p: proto::Product) -> Self {
        Self {
            id: p.id,
            name: p.name,
            price_vnd: p.price_vnd,
            stock: p.stock,
        }
    }
}

impl From<proto::Order> for OrderDto {
    fn from(o: proto::Order) -> Self {
        let status = match proto::OrderStatus::try_from(o.status) {
            Ok(proto::OrderStatus::PendingPayment) => "PENDING_PAYMENT",
            Ok(proto::OrderStatus::Paid) => "PAID",
            Ok(proto::OrderStatus::Cancelled) => "CANCELLED",
            _ => "UNKNOWN",
        };

        let items = o
            .items
            .into_iter()
            .map(|i| OrderItemDto {
                product_id: i.product_id,
                product_name: i.product_name,
                unit_price_vnd: i.unit_price_vnd,
                quantity: i.quantity,
            })
            .collect();

        Self {
            id: o.id,
            user_id: o.user_id,
            items,
            subtotal_vnd: o.subtotal_vnd,
            discount_vnd: o.discount_vnd,
            total_vnd: o.total_vnd,
            status,
            payment_id: (!o.payment_id.is_empty()).then_some(o.payment_id),
        }
    }
}

impl From<proto::Payment> for PaymentDto {
    fn from(p: proto::Payment) -> Self {
        let method = match proto::PaymentMethod::try_from(p.method) {
            Ok(proto::PaymentMethod::Momo) => "MOMO",
            Ok(proto::PaymentMethod::BankTransfer) => "BANK_TRANSFER",
            _ => "UNKNOWN",
        };
        let status = match proto::PaymentStatus::try_from(p.status) {
            Ok(proto::PaymentStatus::Succeeded) => "SUCCEEDED",
            Ok(proto::PaymentStatus::Failed) => "FAILED",
            _ => "UNKNOWN",
        };

        Self {
            id: p.id,
            order_id: p.order_id,
            user_id: p.user_id,
            amount_vnd: p.amount_vnd,
            method,
            status,
            provider_ref: p.provider_ref,
        }
    }
}

fn resolve_user_id(raw_token: Option<&str>) -> Result<String, ApiError> {
    match raw_token.map(str::trim) {
        Some("user_tok_an") => Ok(String::from("U01")),
        Some("user_tok_binh") => Ok(String::from("U02")),
        _ => Err(ApiError::new(
            StatusCode::UNAUTHORIZED,
            "Thiếu hoặc sai header x-user-token (demo: user_tok_an hoặc user_tok_binh)",
        )),
    }
}

fn parse_payment_method(raw: &str) -> Result<proto::PaymentMethod, ApiError> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "momo" => Ok(proto::PaymentMethod::Momo),
        "bank_transfer" => Ok(proto::PaymentMethod::BankTransfer),
        _ => Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Phương thức thanh toán không hợp lệ (hỗ trợ: momo, bank_transfer)",
        )),
    }
}

fn prepare_request<T>(msg: T, user_id: &str) -> Result<tonic::Request<T>, ApiError> {
    let mut req = tonic::Request::new(msg);
    attach_user_id(&mut req, user_id)?;
    Ok(req)
}

async fn user_auth_middleware(mut req: Request, next: Next) -> Response {
    let raw_token = req
        .headers()
        .get("x-user-token")
        .and_then(|v| v.to_str().ok());

    match resolve_user_id(raw_token) {
        Ok(user_id) => {
            req.extensions_mut().insert(AuthenticatedUser { user_id });
            next.run(req).await
        }
        Err(api_err) => api_err.into_response(),
    }
}

async fn healthz() -> Json<HealthDto> {
    Json(HealthDto { status: "ok" })
}

async fn list_products(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
) -> Result<Json<Vec<ProductDto>>, ApiError> {
    let mut client = state.product_client.clone();
    let req = prepare_request(ListProductsRequest {}, &user.user_id)?;

    let res = client.list_products(req).await?.into_inner();
    Ok(Json(res.products.into_iter().map(Into::into).collect()))
}

async fn get_product(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
    Path(id): Path<String>,
) -> Result<Json<ProductDto>, ApiError> {
    let mut client = state.product_client.clone();
    let req = prepare_request(GetProductRequest { id }, &user.user_id)?;

    let product = client
        .get_product(req)
        .await?
        .into_inner()
        .product
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Domain server không trả về dữ liệu sản phẩm",
            )
        })?;

    Ok(Json(product.into()))
}

async fn create_order(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
    Json(body): Json<CreateOrderHttpRequest>,
) -> Result<(StatusCode, Json<OrderDto>), ApiError> {
    let mut client = state.order_client.clone();
    let items = body
        .items
        .into_iter()
        .map(|i| proto::OrderItemInput {
            product_id: i.product_id,
            quantity: i.quantity,
        })
        .collect();

    let req = prepare_request(
        CreateOrderRequest {
            items,
            discount_code: body.discount_code,
        },
        &user.user_id,
    )?;

    let order = client
        .create_order(req)
        .await?
        .into_inner()
        .order
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Domain server không trả về dữ liệu đơn hàng",
            )
        })?;

    Ok((StatusCode::CREATED, Json(order.into())))
}

async fn get_order(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
    Path(id): Path<String>,
) -> Result<Json<OrderDto>, ApiError> {
    let mut client = state.order_client.clone();
    let req = prepare_request(GetOrderRequest { id }, &user.user_id)?;

    let order = client
        .get_order(req)
        .await?
        .into_inner()
        .order
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Domain server không trả về dữ liệu đơn hàng",
            )
        })?;

    Ok(Json(order.into()))
}

async fn pay_order(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
    Path(order_id): Path<String>,
    Json(body): Json<PayOrderHttpRequest>,
) -> Result<Json<PayOrderHttpResponse>, ApiError> {
    let method = parse_payment_method(&body.method)?;
    let mut client = state.order_client.clone();

    let req = prepare_request(
        PayOrderRequest {
            order_id,
            method: method as i32,
        },
        &user.user_id,
    )?;

    let res = client.pay_order(req).await?.into_inner();

    let order = res.order.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "Domain server không trả về đơn hàng sau thanh toán",
        )
    })?;
    let payment = res.payment.ok_or_else(|| {
        ApiError::new(
            StatusCode::BAD_GATEWAY,
            "Domain server không trả về giao dịch thanh toán",
        )
    })?;

    Ok(Json(PayOrderHttpResponse {
        order: order.into(),
        payment: payment.into(),
    }))
}

async fn get_payment(
    State(state): State<AppState>,
    Extension(user): Extension<AuthenticatedUser>,
    Path(id): Path<String>,
) -> Result<Json<PaymentDto>, ApiError> {
    let mut client = state.payment_client.clone();
    let req = prepare_request(GetPaymentRequest { id }, &user.user_id)?;

    let payment = client
        .get_payment(req)
        .await?
        .into_inner()
        .payment
        .ok_or_else(|| {
            ApiError::new(
                StatusCode::BAD_GATEWAY,
                "Domain server không trả về dữ liệu thanh toán",
            )
        })?;

    Ok(Json(payment.into()))
}

fn build_router(state: AppState) -> Router {
    let protected_routes = Router::new()
        .route("/api/products", get(list_products))
        .route("/api/products/{id}", get(get_product))
        .route("/api/orders", post(create_order))
        .route("/api/orders/{id}", get(get_order))
        .route("/api/orders/{id}/pay", post(pay_order))
        .route("/api/payments/{id}", get(get_payment))
        .layer(middleware::from_fn(user_auth_middleware));

    Router::new()
        .route("/healthz", get(healthz))
        .merge(protected_routes)
        .with_state(state)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let http_addr = env_or_default("HTTP_BIND_ADDR", DEFAULT_HTTP_ADDR);
    let grpc_url = env_or_default("GRPC_SERVER_URL", DEFAULT_GRPC_URL);
    let service_token =
        env_secret_or_dev_default("ENTRY_API_SERVICE_TOKEN", DEFAULT_DEV_ENTRY_TOKEN)?;

    let channel = Endpoint::from_shared(grpc_url.clone())?
        .connect_timeout(GRPC_CONNECT_TIMEOUT)
        .timeout(GRPC_REQUEST_TIMEOUT)
        .connect_lazy();
    let interceptor = BearerTokenInterceptor::try_new(&service_token)?;

    let state = AppState {
        product_client: ProductServiceClient::with_interceptor(
            channel.clone(),
            interceptor.clone(),
        ),
        order_client: OrderServiceClient::with_interceptor(channel.clone(), interceptor.clone()),
        payment_client: PaymentServiceClient::with_interceptor(channel, interceptor),
    };

    let app = build_router(state);
    let listener = tokio::net::TcpListener::bind(&http_addr).await?;
    println!("Entry API (Axum) đang chạy tại http://{http_addr} -> gRPC {grpc_url}");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_user_id_accepts_known_and_rejects_unknown() {
        assert_eq!(resolve_user_id(Some("user_tok_an")).unwrap(), "U01");
        assert_eq!(resolve_user_id(Some("  user_tok_binh ")).unwrap(), "U02");
        assert_eq!(
            resolve_user_id(None).unwrap_err().status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            resolve_user_id(Some("fake")).unwrap_err().status,
            StatusCode::UNAUTHORIZED
        );
    }

    #[test]
    fn parse_payment_method_accepts_valid_and_rejects_invalid() {
        assert_eq!(
            parse_payment_method("MoMo").unwrap(),
            proto::PaymentMethod::Momo
        );
        assert_eq!(
            parse_payment_method("bank_transfer").unwrap(),
            proto::PaymentMethod::BankTransfer
        );
        assert_eq!(
            parse_payment_method("crypto").unwrap_err().status,
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn grpc_status_converts_to_expected_http_codes() {
        assert_eq!(
            ApiError::from(Status::unauthenticated("x")).status,
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            ApiError::from(Status::permission_denied("x")).status,
            StatusCode::FORBIDDEN
        );
        assert_eq!(
            ApiError::from(Status::not_found("x")).status,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            ApiError::from(Status::failed_precondition("x")).status,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(
            ApiError::from(Status::unavailable("x")).status,
            StatusCode::SERVICE_UNAVAILABLE
        );
        assert_eq!(
            ApiError::from(Status::deadline_exceeded("x")).status,
            StatusCode::GATEWAY_TIMEOUT
        );
    }
}
