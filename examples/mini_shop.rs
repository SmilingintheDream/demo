use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
enum TrangThai {
    ChoThanhToan,
    DaThanhToan,
}

#[derive(Debug, Clone, PartialEq)]
struct DonHang {
    ma: String,
    tong_tien: u64,
    trang_thai: TrangThai,
}

impl DonHang {
    fn new(ma: &str, tong_tien: u64) -> Self {
        Self {
            ma: String::from(ma),
            tong_tien,
            trang_thai: TrangThai::ChoThanhToan,
        }
    }

    fn thanh_toan(&mut self) -> Result<(), &'static str> {
        if self.trang_thai == TrangThai::DaThanhToan {
            return Err("Đơn đã thanh toán rồi");
        }
        if self.tong_tien == 0 {
            return Err("Tổng tiền phải lớn hơn 0");
        }
        self.trang_thai = TrangThai::DaThanhToan;
        Ok(())
    }
}

// === PORT 1 (tầng Domain): chỉ mô tả CẦN làm gì, không biết lưu vào đâu ===
trait KhoDonHang {
    fn tim(&self, ma: &str) -> Option<DonHang>;
    fn luu(&mut self, don: DonHang);
}

// === ADAPTER (tầng Infrastructure): cài đặt cụ thể bằng HashMap trong RAM ===
struct KhoRam {
    du_lieu: HashMap<String, DonHang>,
}

impl KhoRam {
    fn new() -> Self {
        Self {
            du_lieu: HashMap::new(),
        }
    }
}

impl KhoDonHang for KhoRam {
    fn tim(&self, ma: &str) -> Option<DonHang> {
        self.du_lieu.get(ma).cloned()
    }

    fn luu(&mut self, don: DonHang) {
        self.du_lieu.insert(don.ma.clone(), don);
    }
}

// === PORT 2 (tầng Domain): chỉ mô tả việc thu tiền, không biết MoMo hay VNPay ===
trait CongThanhToan {
    fn thu_tien(&self, ma_don: &str, so_tien: u64) -> Result<(), &'static str>;
}

// === ADAPTER (tầng Infrastructure): cổng giả lập để test cả ca thành công lẫn bị từ chối ===
struct CongThanhToanGia {
    cho_phep: bool,
}

impl CongThanhToan for CongThanhToanGia {
    fn thu_tien(&self, _ma_don: &str, _so_tien: u64) -> Result<(), &'static str> {
        if self.cho_phep {
            Ok(())
        } else {
            Err("Cổng thanh toán từ chối")
        }
    }
}

// === USE CASE (tầng Application): chỉ phụ thuộc các trait, không nhắc struct hạ tầng ===
fn xu_ly_thanh_toan<K: KhoDonHang, C: CongThanhToan>(
    kho: &mut K,
    cong: &C,
    ma: &str,
) -> Result<DonHang, &'static str> {
    let mut don = kho.tim(ma).ok_or("Không tìm thấy đơn hàng")?;
    don.thanh_toan()?;
    cong.thu_tien(&don.ma, don.tong_tien)?;
    kho.luu(don.clone());
    Ok(don)
}

#[derive(Debug, Clone, PartialEq)]
struct SanPham {
    #[allow(dead_code)] // giữ lại cho bước mở rộng in hóa đơn
    ten: String,
    gia: u64,
}

impl SanPham {
    fn new(ten: &str, gia: u64) -> Self {
        Self {
            ten: String::from(ten),
            gia,
        }
    }
}

// === DOMAIN SERVICE (Stateless): không giữ trường dữ liệu, không đụng HashMap/DB ===
struct TinhTienService;

impl TinhTienService {
    fn tao_don(ma: &str, ds: &[SanPham], giam_phan_tram: u64) -> Result<DonHang, &'static str> {
        if ds.is_empty() {
            return Err("Giỏ hàng trống");
        }
        if giam_phan_tram > 100 {
            return Err("Phần trăm giảm giá không hợp lệ");
        }

        let tam_tinh: u64 = ds.iter().map(|sp| sp.gia).sum();
        let tong_tien = tam_tinh - (tam_tinh * giam_phan_tram / 100);

        Ok(DonHang::new(ma, tong_tien))
    }
}

fn main() {
    let mut kho = KhoRam::new();
    let cong_ok = CongThanhToanGia { cho_phep: true };
    let gio_hang = vec![
        SanPham::new("Bàn phím", 500_000),
        SanPham::new("Chuột", 300_000),
    ];

    let don = TinhTienService::tao_don("ORD-01", &gio_hang, 10).unwrap();
    println!("Đơn vừa tạo: {:?}", don);

    kho.luu(don);
    println!(
        "Thanh toán lần 1: {:?}",
        xu_ly_thanh_toan(&mut kho, &cong_ok, "ORD-01")
    );
    println!(
        "Thanh toán lần 2: {:?}",
        xu_ly_thanh_toan(&mut kho, &cong_ok, "ORD-01")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thanh_toan_hop_le_doi_trang_thai() {
        let mut don = DonHang::new("ORD-01", 150_000);
        assert_eq!(don.thanh_toan(), Ok(()));
        assert_eq!(don.trang_thai, TrangThai::DaThanhToan);
    }

    #[test]
    fn khong_cho_thanh_toan_2_lan() {
        let mut don = DonHang::new("ORD-02", 150_000);
        let _ = don.thanh_toan();
        assert_eq!(don.thanh_toan(), Err("Đơn đã thanh toán rồi"));
    }

    #[test]
    fn khong_cho_thanh_toan_don_0_dong() {
        let mut don = DonHang::new("ORD-03", 0);
        assert_eq!(don.thanh_toan(), Err("Tổng tiền phải lớn hơn 0"));
        assert_eq!(don.trang_thai, TrangThai::ChoThanhToan);
    }

    #[test]
    fn xu_ly_thanh_toan_khong_tim_thay_don() {
        let mut kho = KhoRam::new();
        let cong = CongThanhToanGia { cho_phep: true };
        let ket_qua = xu_ly_thanh_toan(&mut kho, &cong, "ORD-99");
        assert_eq!(ket_qua, Err("Không tìm thấy đơn hàng"));
    }

    #[test]
    fn xu_ly_thanh_toan_luu_trang_thai_moi() {
        let mut kho = KhoRam::new();
        let cong = CongThanhToanGia { cho_phep: true };
        kho.luu(DonHang::new("ORD-01", 150_000));
        let _ = xu_ly_thanh_toan(&mut kho, &cong, "ORD-01").unwrap();
        let trang_thai_moi = kho.tim("ORD-01").unwrap().trang_thai;
        assert_eq!(trang_thai_moi, TrangThai::DaThanhToan);
    }

    #[test]
    fn tao_don_ap_dung_giam_gia_dung() {
        let gio = vec![
            SanPham::new("Bàn phím", 500_000),
            SanPham::new("Chuột", 300_000),
        ];
        let don = TinhTienService::tao_don("ORD-10", &gio, 10).unwrap();

        assert_eq!(don.tong_tien, 720_000);
        assert_eq!(don.trang_thai, TrangThai::ChoThanhToan);
    }

    #[test]
    fn tao_don_tu_choi_gio_rong_hoac_giam_qua_100() {
        let gio = vec![SanPham::new("Chuột", 300_000)];
        let kq_rong = TinhTienService::tao_don("ORD-11", &[], 0);
        assert_eq!(kq_rong, Err("Giỏ hàng trống"));

        let kq_sai = TinhTienService::tao_don("ORD-12", &gio, 120);
        assert_eq!(kq_sai, Err("Phần trăm giảm giá không hợp lệ"));
    }

    #[test]
    fn xu_ly_thanh_toan_bi_cong_tu_choi_giu_nguyen_trang_thai() {
        let mut kho = KhoRam::new();
        kho.luu(DonHang::new("ORD-20", 200_000));
        let cong_loi = CongThanhToanGia { cho_phep: false };

        let kq = xu_ly_thanh_toan(&mut kho, &cong_loi, "ORD-20");
        assert_eq!(kq, Err("Cổng thanh toán từ chối"));
        assert_eq!(
            kho.tim("ORD-20").unwrap().trang_thai,
            TrangThai::ChoThanhToan
        );
    }
}