use std::sync::Arc;

use super::domain::{Product, ProductError, ProductReader, StockReserver};

pub struct ListProductsUseCase {
    reader: Arc<dyn ProductReader>,
}

impl ListProductsUseCase {
    pub fn new(reader: Arc<dyn ProductReader>) -> Self {
        Self { reader }
    }

    pub fn execute(&self) -> Result<Vec<Product>, ProductError> {
        self.reader.list()
    }
}

pub struct GetProductUseCase {
    reader: Arc<dyn ProductReader>,
}

impl GetProductUseCase {
    pub fn new(reader: Arc<dyn ProductReader>) -> Self {
        Self { reader }
    }

    pub fn execute(&self, id: &str) -> Result<Product, ProductError> {
        let clean_id = id.trim();
        if clean_id.is_empty() {
            return Err(ProductError::NotFound(String::from("")));
        }

        self.reader
            .find_by_id(clean_id)?
            .ok_or_else(|| ProductError::NotFound(clean_id.to_string()))
    }
}

pub struct ReserveStockUseCase {
    reserver: Arc<dyn StockReserver>,
}

impl ReserveStockUseCase {
    pub fn new(reserver: Arc<dyn StockReserver>) -> Self {
        Self { reserver }
    }

    pub fn execute(&self, product_id: &str, quantity: u32) -> Result<Product, ProductError> {
        if quantity == 0 {
            return Err(ProductError::InvalidQuantity);
        }
        self.reserver.reserve_stock(product_id.trim(), quantity)
    }
}

pub struct ReleaseStockUseCase {
    reserver: Arc<dyn StockReserver>,
}

impl ReleaseStockUseCase {
    pub fn new(reserver: Arc<dyn StockReserver>) -> Self {
        Self { reserver }
    }

    pub fn execute(&self, product_id: &str, quantity: u32) -> Result<(), ProductError> {
        if quantity == 0 {
            return Err(ProductError::InvalidQuantity);
        }
        self.reserver.release_stock(product_id.trim(), quantity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct EmptyReader;
    impl ProductReader for EmptyReader {
        fn list(&self) -> Result<Vec<Product>, ProductError> {
            Ok(Vec::new())
        }

        fn find_by_id(&self, _id: &str) -> Result<Option<Product>, ProductError> {
            Ok(None)
        }
    }

    struct CountingReserver {
        calls: Mutex<u32>,
    }

    impl StockReserver for CountingReserver {
        fn reserve_stock(&self, product_id: &str, _quantity: u32) -> Result<Product, ProductError> {
            *self.calls.lock().unwrap() += 1;
            Err(ProductError::NotFound(product_id.to_string()))
        }

        fn release_stock(&self, _product_id: &str, _quantity: u32) -> Result<(), ProductError> {
            Ok(())
        }
    }

    #[test]
    fn get_product_returns_not_found_when_missing() {
        let uc = GetProductUseCase::new(Arc::new(EmptyReader));
        assert_eq!(
            uc.execute("P99"),
            Err(ProductError::NotFound(String::from("P99")))
        );
    }

    #[test]
    fn reserve_stock_rejects_zero_without_calling_reserver() {
        let fake = Arc::new(CountingReserver {
            calls: Mutex::new(0),
        });
        let uc = ReserveStockUseCase::new(fake.clone());

        assert_eq!(uc.execute("P1", 0), Err(ProductError::InvalidQuantity));
        assert_eq!(*fake.calls.lock().unwrap(), 0);
    }
}
