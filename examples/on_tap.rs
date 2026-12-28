struct MonAn {
    #[allow(dead_code)]
    ten: &'static str,
    gia: u32,
    con_mon: bool,
}

// TODO 1: Cộng `gia` của các món thỏa cả 2 điều kiện:
// - `m.con_mon` là true
// - `m.gia <= gia_toi_da`
// Gợi ý: `thuc_don.iter().filter(...).map(...).sum()`
fn tong_tien_mon_con(thuc_don: &[MonAn], gia_toi_da: u32) -> u32 {
    thuc_don
        .iter()
        .filter(|m| m.con_mon && m.gia <= gia_toi_da)
        .map(|m| m.gia)
        .sum()
}

fn main() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tinh_dung_mon_con_va_trong_tam_gia() {
        let thuc_don = vec![
            MonAn { ten: "Phở", gia: 45_000, con_mon: true },
            MonAn { ten: "Bún bò", gia: 55_000, con_mon: true },
            MonAn { ten: "Cơm tấm", gia: 40_000, con_mon: false },
            MonAn { ten: "Trà đá", gia: 5_000, con_mon: true },
        ];
        // TODO 2: Kiểm tra `tong_tien_mon_con(&thuc_don, 45_000)` == 50_000
        let kq1 = tong_tien_mon_con(&thuc_don, 45_000);
        assert_eq!(kq1, 50_000);
    }

    // TODO 3: Tự thêm 2 hàm `#[test]` riêng:
    // - Với `gia_toi_da = 4_000` (không món nào khớp) -> 0
    // - Với mảng rỗng `&[]` và `gia_toi_da = 50_000` -> 0
    #[test]
    fn khong_co_mon_nao_trong_tam_gia() {
        let thuc_don = vec![
            MonAn { ten: "Phở", gia: 45_000, con_mon: true },
            MonAn { ten: "Trà đá", gia: 5_000, con_mon: true },
        ];
        let kq2 = tong_tien_mon_con(&thuc_don, 4_000);
        assert_eq!(kq2, 0);
    }

    #[test]
    fn thuc_don_rong_tra_ve_0() {
        let kq3 = tong_tien_mon_con(&[], 50_000);
        assert_eq!(kq3, 0);
    }
}