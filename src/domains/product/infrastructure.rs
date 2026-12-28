use std::collections::HashMap;
use std::sync::RwLock;

use super::domain::{Product, ProductError, ProductReader, StockReserver};

pub struct InMemoryProductRepo {
    products: RwLock<HashMap<String, Product>>,
}

impl InMemoryProductRepo {
    pub fn new(seed: Vec<Product>) -> Self {
        let map = seed.into_iter().map(|p| (p.id.clone(), p)).collect();
        Self {
            products: RwLock::new(map),
        }
    }

    pub fn seeded_demo() -> Self {
        Self::new(vec![
            Product::new("P1", "Bàn phím cơ Keychron", 1_500_000, 10),
            Product::new("P2", "Chuột không dây Logitech", 750_000, 15),
            Product::new("P3", "Tai nghe chống ồn Sony", 2_200_000, 3),
        ])
    }
}

impl ProductReader for InMemoryProductRepo {
    fn list(&self) -> Result<Vec<Product>, ProductError> {
        let guard = self
            .products
            .read()
            .map_err(|_| ProductError::Internal(String::from("Lỗi đọc khóa kho sản phẩm")))?;

        let mut items: Vec<Product> = guard.values().cloned().collect();
        items.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(items)
    }

    fn find_by_id(&self, id: &str) -> Result<Option<Product>, ProductError> {
        let guard = self
            .products
            .read()
            .map_err(|_| ProductError::Internal(String::from("Lỗi đọc khóa kho sản phẩm")))?;

        Ok(guard.get(id).cloned())
    }
}

impl StockReserver for InMemoryProductRepo {
    fn reserve_stock(&self, product_id: &str, quantity: u32) -> Result<Product, ProductError> {
        let mut guard = self
            .products
            .write()
            .map_err(|_| ProductError::Internal(String::from("Lỗi ghi khóa kho sản phẩm")))?;

        let product = guard
            .get_mut(product_id)
            .ok_or_else(|| ProductError::NotFound(product_id.to_string()))?;

        product.reserve(quantity)?;
        Ok(product.clone())
    }

    fn release_stock(&self, product_id: &str, quantity: u32) -> Result<(), ProductError> {
        if quantity == 0 {
            return Err(ProductError::InvalidQuantity);
        }

        let mut guard = self
            .products
            .write()
            .map_err(|_| ProductError::Internal(String::from("Lỗi ghi khóa kho sản phẩm")))?;

        let product = guard
            .get_mut(product_id)
            .ok_or_else(|| ProductError::NotFound(product_id.to_string()))?;

        product.release(quantity);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_and_release_update_stock() {
        let repo = InMemoryProductRepo::new(vec![Product::new("P1", "Chuột", 500_000, 4)]);
        let updated = repo.reserve_stock("P1", 3).unwrap();
        assert_eq!(updated.stock, 1);

        repo.release_stock("P1", 2).unwrap();
        let reloaded = repo.find_by_id("P1").unwrap().unwrap();
        assert_eq!(reloaded.stock, 3);
    }
}
