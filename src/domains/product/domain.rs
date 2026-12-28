use thiserror::Error;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub id: String,
    pub name: String,
    pub price_vnd: u64,
    pub stock: u32,
}

#[derive(Error, Debug, Clone, PartialEq, Eq)]
pub enum ProductError {
    #[error("Không tìm thấy sản phẩm '{0}'")]
    NotFound(String),

    #[error("Số lượng sản phẩm phải lớn hơn 0")]
    InvalidQuantity,

    #[error("Sản phẩm '{product_id}' không đủ tồn kho (còn {available}, cần {requested})")]
    OutOfStock {
        product_id: String,
        available: u32,
        requested: u32,
    },

    #[error("Lỗi nội bộ kho sản phẩm: {0}")]
    Internal(String),
}

impl Product {
    pub fn new(id: &str, name: &str, price_vnd: u64, stock: u32) -> Self {
        Self {
            id: id.to_string(),
            name: name.to_string(),
            price_vnd,
            stock,
        }
    }

    pub fn ensure_available(&self, quantity: u32) -> Result<(), ProductError> {
        if quantity == 0 {
            return Err(ProductError::InvalidQuantity);
        }
        if self.stock < quantity {
            return Err(ProductError::OutOfStock {
                product_id: self.id.clone(),
                available: self.stock,
                requested: quantity,
            });
        }
        Ok(())
    }

    pub fn reserve(&mut self, quantity: u32) -> Result<(), ProductError> {
        self.ensure_available(quantity)?;
        self.stock -= quantity;
        Ok(())
    }

    pub fn release(&mut self, quantity: u32) {
        self.stock = self.stock.saturating_add(quantity);
    }
}

pub trait ProductReader: Send + Sync {
    fn list(&self) -> Result<Vec<Product>, ProductError>;
    fn find_by_id(&self, id: &str) -> Result<Option<Product>, ProductError>;
}

pub trait StockReserver: Send + Sync {
    fn reserve_stock(&self, product_id: &str, quantity: u32) -> Result<Product, ProductError>;
    fn release_stock(&self, product_id: &str, quantity: u32) -> Result<(), ProductError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_decrements_stock_when_enough() {
        let mut p = Product::new("P1", "Bàn phím cơ", 850_000, 5);
        p.reserve(2).unwrap();
        assert_eq!(p.stock, 3);
        p.release(2);
        assert_eq!(p.stock, 5);
    }

    #[test]
    fn reserve_rejects_zero_or_excess_quantity() {
        let mut p = Product::new("P1", "Bàn phím cơ", 850_000, 3);
        assert_eq!(p.reserve(0), Err(ProductError::InvalidQuantity));
        assert_eq!(
            p.reserve(5),
            Err(ProductError::OutOfStock {
                product_id: String::from("P1"),
                available: 3,
                requested: 5,
            })
        );
        assert_eq!(p.stock, 3);
    }
}
