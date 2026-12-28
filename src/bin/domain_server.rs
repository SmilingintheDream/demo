use std::net::SocketAddr;
use std::sync::Arc;
use tonic::transport::Server;

use shop_demo::domains::order::{
    application::{CreateOrderUseCase, GetOrderUseCase, PayOrderUseCase},
    domain::{OrderRepository, PaymentProcessor, ProductCatalog},
    infrastructure::{InMemoryOrderRepo, LocalPaymentAdapter, LocalProductCatalogAdapter},
    presentation::OrderGrpcHandler,
};
use shop_demo::domains::payment::{
    application::{ChargePaymentUseCase, GetPaymentUseCase},
    domain::{PaymentGateway, PaymentRepository},
    infrastructure::{InMemoryPaymentRepo, MockPaymentGateway},
    presentation::PaymentGrpcHandler,
};
use shop_demo::domains::product::{
    application::{
        GetProductUseCase, ListProductsUseCase, ReleaseStockUseCase, ReserveStockUseCase,
    },
    domain::{ProductReader, StockReserver},
    infrastructure::InMemoryProductRepo,
    presentation::ProductGrpcHandler,
};
use shop_demo::proto::{
    order_service_server::OrderServiceServer, payment_service_server::PaymentServiceServer,
    product_service_server::ProductServiceServer,
};
use shop_demo::shared::auth::{
    CallerIdentity, ServiceCredential, StaticTokenVerifier, TokenVerifier,
};
use shop_demo::shared::grpc_auth::AuthInterceptor;

const DEFAULT_GRPC_ADDR: &str = "127.0.0.1:50051";
const DEFAULT_DEV_ENTRY_TOKEN: &str = "dev_entry_token_999";
const DEFAULT_DEV_NOTIFY_TOKEN: &str = "dev_notify_token_111";

fn read_env_or_dev_default(name: &str, default_value: &str) -> String {
    match std::env::var(name) {
        Ok(val) if !val.trim().is_empty() => val,
        _ => {
            eprintln!(
                "[CẢNH BÁO DEV] Chưa đặt biến môi trường '{name}', đang dùng giá trị mặc định cho demo local."
            );
            default_value.to_string()
        }
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let addr: SocketAddr =
        read_env_or_dev_default("GRPC_BIND_ADDR", DEFAULT_GRPC_ADDR).parse()?;

    let entry_token = read_env_or_dev_default("ENTRY_API_SERVICE_TOKEN", DEFAULT_DEV_ENTRY_TOKEN);
    let notify_token = read_env_or_dev_default("NOTIFY_SERVICE_TOKEN", DEFAULT_DEV_NOTIFY_TOKEN);

    let verifier: Arc<dyn TokenVerifier> = Arc::new(StaticTokenVerifier::new(vec![
        ServiceCredential::new(
            entry_token,
            CallerIdentity::new(
                "entry-api",
                &[
                    "product:read",
                    "order:create",
                    "order:read",
                    "order:pay",
                    "payment:read",
                ],
            ),
        ),
        ServiceCredential::new(
            notify_token,
            CallerIdentity::new("notification-service", &["email:send"]),
        ),
    ]));
    let auth_interceptor = AuthInterceptor::new(verifier);

    let product_repo = Arc::new(InMemoryProductRepo::seeded_demo());
    let product_reader: Arc<dyn ProductReader> = product_repo.clone();
    let stock_reserver: Arc<dyn StockReserver> = product_repo;

    let list_products_uc = Arc::new(ListProductsUseCase::new(product_reader.clone()));
    let get_product_uc = Arc::new(GetProductUseCase::new(product_reader));
    let reserve_stock_uc = Arc::new(ReserveStockUseCase::new(stock_reserver.clone()));
    let release_stock_uc = Arc::new(ReleaseStockUseCase::new(stock_reserver));

    let product_handler = ProductGrpcHandler::new(
        list_products_uc,
        get_product_uc,
        reserve_stock_uc.clone(),
    );

    let payment_repo: Arc<dyn PaymentRepository> = Arc::new(InMemoryPaymentRepo::new());
    let payment_gateway: Arc<dyn PaymentGateway> = Arc::new(MockPaymentGateway);

    let charge_payment_uc = Arc::new(ChargePaymentUseCase::new(
        payment_repo.clone(),
        payment_gateway,
    ));
    let get_payment_uc = Arc::new(GetPaymentUseCase::new(payment_repo));

    let payment_handler = PaymentGrpcHandler::new(charge_payment_uc.clone(), get_payment_uc);

    let order_repo: Arc<dyn OrderRepository> = Arc::new(InMemoryOrderRepo::new());
    let catalog_adapter: Arc<dyn ProductCatalog> = Arc::new(LocalProductCatalogAdapter::new(
        reserve_stock_uc,
        release_stock_uc,
    ));
    let payment_adapter: Arc<dyn PaymentProcessor> =
        Arc::new(LocalPaymentAdapter::new(charge_payment_uc));

    let order_handler = OrderGrpcHandler::new(
        Arc::new(CreateOrderUseCase::new(order_repo.clone(), catalog_adapter)),
        Arc::new(GetOrderUseCase::new(order_repo.clone())),
        Arc::new(PayOrderUseCase::new(order_repo, payment_adapter)),
    );

    println!("Domain gRPC Server đang chạy tại {addr}");
    Server::builder()
        .add_service(ProductServiceServer::with_interceptor(
            product_handler,
            auth_interceptor.clone(),
        ))
        .add_service(OrderServiceServer::with_interceptor(
            order_handler,
            auth_interceptor.clone(),
        ))
        .add_service(PaymentServiceServer::with_interceptor(
            payment_handler,
            auth_interceptor,
        ))
        .serve(addr)
        .await?;

    Ok(())
}