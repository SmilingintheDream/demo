use std::sync::Arc;
use tonic::{Request, Response, Status};

use crate::proto::{
    self, GetProductRequest, GetProductResponse, ListProductsRequest, ListProductsResponse,
    ReserveStockRequest, ReserveStockResponse, product_service_server::ProductService,
};
use crate::shared::grpc_auth::require_scope;

use super::application::{GetProductUseCase, ListProductsUseCase, ReserveStockUseCase};
use super::domain::{Product, ProductError};

fn map_product_error(err: ProductError) -> Status {
    let msg = err.to_string();
    match err {
        ProductError::NotFound(_) => Status::not_found(msg),
        ProductError::InvalidQuantity => Status::invalid_argument(msg),
        ProductError::OutOfStock { .. } => Status::failed_precondition(msg),
        ProductError::Internal(_) => Status::internal(msg),
    }
}

fn to_proto(product: Product) -> proto::Product {
    proto::Product {
        id: product.id,
        name: product.name,
        price_vnd: product.price_vnd,
        stock: product.stock,
    }
}

pub struct ProductGrpcHandler {
    list_uc: Arc<ListProductsUseCase>,
    get_uc: Arc<GetProductUseCase>,
    reserve_uc: Arc<ReserveStockUseCase>,
}

impl ProductGrpcHandler {
    pub fn new(
        list_uc: Arc<ListProductsUseCase>,
        get_uc: Arc<GetProductUseCase>,
        reserve_uc: Arc<ReserveStockUseCase>,
    ) -> Self {
        Self {
            list_uc,
            get_uc,
            reserve_uc,
        }
    }
}

#[tonic::async_trait]
impl ProductService for ProductGrpcHandler {
    async fn list_products(
        &self,
        request: Request<ListProductsRequest>,
    ) -> Result<Response<ListProductsResponse>, Status> {
        require_scope(&request, "product:read")?;

        let products = self
            .list_uc
            .execute()
            .map_err(map_product_error)?
            .into_iter()
            .map(to_proto)
            .collect();

        Ok(Response::new(ListProductsResponse { products }))
    }

    async fn get_product(
        &self,
        request: Request<GetProductRequest>,
    ) -> Result<Response<GetProductResponse>, Status> {
        require_scope(&request, "product:read")?;

        let id = request.into_inner().id;
        let product = self.get_uc.execute(&id).map_err(map_product_error)?;

        Ok(Response::new(GetProductResponse {
            product: Some(to_proto(product)),
        }))
    }

    async fn reserve_stock(
        &self,
        request: Request<ReserveStockRequest>,
    ) -> Result<Response<ReserveStockResponse>, Status> {
        require_scope(&request, "product:write")?;

        let inner = request.into_inner();
        let product = self
            .reserve_uc
            .execute(&inner.product_id, inner.quantity)
            .map_err(map_product_error)?;

        Ok(Response::new(ReserveStockResponse {
            product: Some(to_proto(product)),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domains::product::domain::{ProductReader, StockReserver};
    use crate::domains::product::infrastructure::InMemoryProductRepo;
    use crate::shared::auth::CallerIdentity;
    use tonic::Code;

    fn build_handler() -> ProductGrpcHandler {
        let repo = Arc::new(InMemoryProductRepo::seeded_demo());
        let reader: Arc<dyn ProductReader> = repo.clone();
        let reserver: Arc<dyn StockReserver> = repo;

        ProductGrpcHandler::new(
            Arc::new(ListProductsUseCase::new(reader.clone())),
            Arc::new(GetProductUseCase::new(reader)),
            Arc::new(ReserveStockUseCase::new(reserver)),
        )
    }

    #[tokio::test]
    async fn list_products_checks_scope() {
        let handler = build_handler();

        let mut denied_req = Request::new(ListProductsRequest {});
        denied_req
            .extensions_mut()
            .insert(CallerIdentity::new("notify-svc", &["email:send"]));
        let err = handler.list_products(denied_req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);

        let mut ok_req = Request::new(ListProductsRequest {});
        ok_req
            .extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["product:read"]));
        let res = handler.list_products(ok_req).await.unwrap().into_inner();
        assert_eq!(res.products.len(), 3);
    }

    #[tokio::test]
    async fn reserve_stock_denies_read_only_caller() {
        let handler = build_handler();

        let mut req = Request::new(ReserveStockRequest {
            product_id: String::from("P1"),
            quantity: 1,
        });
        req.extensions_mut()
            .insert(CallerIdentity::new("entry-api", &["product:read"]));

        let err = handler.reserve_stock(req).await.unwrap_err();
        assert_eq!(err.code(), Code::PermissionDenied);
    }
}
