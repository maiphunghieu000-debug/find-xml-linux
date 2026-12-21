/**
 * ============================================================================
 * GOOGLE APPS SCRIPT - BÓC TÁCH HÓA ĐƠN ĐIỆN TỬ XML TT78/NĐ123 WEB APP
 * Tệp: Code.gs
 * Kiến trúc: Full-screen Web App & Container-bound Spreadsheet Tool
 * ============================================================================
 */

/**
 * Phục vụ ứng dụng Web App toàn màn hình (Full-screen UI)
 */
function doGet() {
  return HtmlService.createTemplateFromFile('Index')
    .evaluate()
    .setTitle('Trình Bóc Tách Hóa Đơn Điện Tử XML (TT78/NĐ123)')
    .addMetaTag('viewport', 'width=device-width, initial-scale=1.0')
    .setXFrameOptionsMode(HtmlService.XFrameOptionsMode.ALLOWALL);
}

/**
 * Khởi tạo Menu tùy chỉnh trên thanh công cụ Google Sheets khi mở file
 */
function onOpen() {
  const ui = SpreadsheetApp.getUi();
  ui.createMenu('⚡ Hóa Đơn Điện Tử')
    .addItem('🚀 Mở Ứng Dụng Bóc Tách (Toàn Màn Hình)', 'openWebAppModal')
    .addSeparator()
    .addItem('🧹 Làm Sạch Sheet Bảng Kê', 'clearSheetsData')
    .addToUi();
}

/**
 * Mở ứng dụng dưới dạng Hộp thoại kích thước cực đại trong Google Sheets
 */
function openWebAppModal() {
  const html = HtmlService.createTemplateFromFile('Index')
    .evaluate()
    .setTitle('Trình Bóc Tách Hóa Đơn Điện Tử XML TT78/NĐ123')
    .setWidth(1200)
    .setHeight(800);
  SpreadsheetApp.getUi().showModalDialog(html, '⚡ Trình Bóc Tách Hóa Đơn XML TT78 & NĐ123');
}

/**
 * Ghi dữ liệu siêu tốc vào Google Sheets (Batch Write bằng setValues() 1 lần duy nhất)
 * 
 * @param {Array<Object>} invoicesData Mảng đối tượng bảng kê tổng hợp hóa đơn
 * @param {Array<Object>} itemsData Mảng đối tượng chi tiết từng mặt hàng
 * @return {Object} Kết quả ghi dữ liệu { success: boolean, countInvoices: number, countItems: number, spreadsheetUrl: string }
 */
function syncDataToSpreadsheet(invoicesData, itemsData) {
  try {
    let ss = SpreadsheetApp.getActiveSpreadsheet();
    if (!ss) {
      // Nếu là standalone Web App, tạo mới một Spreadsheet để lưu trữ
      ss = SpreadsheetApp.create('Bang_Ke_Hoa_Don_XML_' + Utilities.formatDate(new Date(), 'GMT+7', 'yyyyMMdd_HHmmss'));
    }

    // ========================================================================
    // 1. GHI SHEET 1: Bang_Ke_Tong_Hop
    // ========================================================================
    const sheetInvoicesName = 'Bang_Ke_Tong_Hop';
    let sheetInvoices = ss.getSheetByName(sheetInvoicesName);
    if (!sheetInvoices) {
      sheetInvoices = ss.insertSheet(sheetInvoicesName, 0);
    } else {
      sheetInvoices.clear(); // Xóa sạch dữ liệu và định dạng cũ
    }

    const invoicesHeaders = [
      'STT',
      'Số Hóa Đơn',
      'Ký Hiệu HĐ',
      'Ngày Lập',
      'MST Bên Bán',
      'Tên Đơn Vị Bán',
      'MST Bên Mua',
      'Tên Đơn Vị Mua',
      'Tiền Chưa Thuế (VNĐ)',
      'Tiền Thuế GTGT (VNĐ)',
      'Tổng Thanh Toán (VNĐ)',
      'Tên Tệp XML'
    ];

    const invoicesRows = [invoicesHeaders];
    let sumBeforeTax = 0;
    let sumTax = 0;
    let sumTotal = 0;

    if (Array.isArray(invoicesData) && invoicesData.length > 0) {
      invoicesData.forEach((inv, index) => {
        const beforeTax = Number(inv.totalBeforeTax) || 0;
        const tax = Number(inv.taxAmount) || 0;
        const total = Number(inv.totalAmount) || 0;

        sumBeforeTax += beforeTax;
        sumTax += tax;
        sumTotal += total;

        invoicesRows.push([
          index + 1,
          inv.number || '',
          inv.series || '',
          inv.date || '',
          inv.sellerTax || '',
          inv.sellerName || '',
          inv.buyerTax || '',
          inv.buyerName || '',
          beforeTax,
          tax,
          total,
          inv.fileName || ''
        ]);
      });

      // Dòng tổng cộng cuối bảng
      invoicesRows.push([
        '',
        '',
        '',
        '',
        'TỔNG CỘNG',
        `${invoicesData.length} hóa đơn`,
        '',
        '',
        sumBeforeTax,
        sumTax,
        sumTotal,
        ''
      ]);
    }

    // Ghi toàn bộ dữ liệu Sheet 1 trong 1 lệnh duy nhất (Batch Write)
    if (invoicesRows.length > 0) {
      const invRange = sheetInvoices.getRange(1, 1, invoicesRows.length, invoicesHeaders.length);
      invRange.setValues(invoicesRows);

      // Định dạng dòng tiêu đề
      const headerRange = sheetInvoices.getRange(1, 1, 1, invoicesHeaders.length);
      headerRange.setBackground('#f1f5f9')
                 .setFontColor('#0f172a')
                 .setFontWeight('bold')
                 .setHorizontalAlignment('center')
                 .setVerticalAlignment('middle');
      
      sheetInvoices.setRowHeight(1, 35);
      sheetInvoices.setFrozenRows(1);

      const dataRowCount = invoicesRows.length - 1;
      if (dataRowCount > 0) {
        // Căn giữa STT, Số HĐ, Ký hiệu, Ngày lập, MST
        sheetInvoices.getRange(2, 1, dataRowCount, 1).setHorizontalAlignment('center');
        sheetInvoices.getRange(2, 2, dataRowCount, 3).setHorizontalAlignment('center');
        sheetInvoices.getRange(2, 5, dataRowCount, 1).setHorizontalAlignment('center');
        sheetInvoices.getRange(2, 7, dataRowCount, 1).setHorizontalAlignment('center');

        // Định dạng tiền tệ VND (#,##0) cho các cột 9, 10, 11
        const moneyRange = sheetInvoices.getRange(2, 9, dataRowCount, 3);
        moneyRange.setNumberFormat('#,##0').setHorizontalAlignment('right');

        // Định dạng dòng tổng cộng
        if (invoicesData.length > 0) {
          const summaryRowIndex = invoicesRows.length;
          const summaryRange = sheetInvoices.getRange(summaryRowIndex, 1, 1, invoicesHeaders.length);
          summaryRange.setBackground('#f8fafc')
                      .setFontWeight('bold')
                      .setBorder(true, null, true, null, null, null, '#94a3b8', SpreadsheetApp.BorderStyle.SOLID_MEDIUM);
        }
      }

      sheetInvoices.autoResizeColumns(1, invoicesHeaders.length);
      sheetInvoices.setColumnWidth(6, Math.max(sheetInvoices.getColumnWidth(6), 240)); // Tên bán
      sheetInvoices.setColumnWidth(8, Math.max(sheetInvoices.getColumnWidth(8), 240)); // Tên mua
    }

    // ========================================================================
    // 2. GHI SHEET 2: Chi_Tiet_Hang_Hoa
    // ========================================================================
    const sheetItemsName = 'Chi_Tiet_Hang_Hoa';
    let sheetItems = ss.getSheetByName(sheetItemsName);
    if (!sheetItems) {
      sheetItems = ss.insertSheet(sheetItemsName, 1);
    } else {
      sheetItems.clear();
    }

    const itemsHeaders = [
      'STT',
      'Số Hóa Đơn',
      'Ký Hiệu HĐ',
      'Ngày Lập',
      'Tên Đơn Vị Bán',
      'Tên Hàng Hóa / Dịch Vụ',
      'Đơn Vị Tính',
      'Số Lượng',
      'Đơn Giá (VNĐ)',
      'Thành Tiền (VNĐ)',
      'Thuế Suất',
      'Tiền Thuế (VNĐ)'
    ];

    const itemsRows = [itemsHeaders];
    let sumItemQty = 0;
    let sumItemAmount = 0;
    let sumItemTax = 0;

    if (Array.isArray(itemsData) && itemsData.length > 0) {
      itemsData.forEach((it, idx) => {
        const qty = Number(it.qty) || 0;
        const price = Number(it.price) || 0;
        const amount = Number(it.amount) || 0;
        const tax = Number(it.taxAmount) || 0;

        sumItemQty += qty;
        sumItemAmount += amount;
        sumItemTax += tax;

        itemsRows.push([
          idx + 1,
          it.number || '',
          it.series || '',
          it.date || '',
          it.sellerName || '',
          it.name || '',
          it.unit || '',
          qty,
          price,
          amount,
          it.taxRate || '',
          tax
        ]);
      });

      // Dòng tổng cộng chi tiết
      itemsRows.push([
        '',
        '',
        '',
        '',
        'TỔNG CỘNG',
        `${itemsData.length} dòng hàng hóa`,
        '',
        sumItemQty,
        '',
        sumItemAmount,
        '',
        sumItemTax
      ]);
    }

    // Ghi toàn bộ dữ liệu Sheet 2 trong 1 lệnh duy nhất (Batch Write)
    if (itemsRows.length > 0) {
      const itRange = sheetItems.getRange(1, 1, itemsRows.length, itemsHeaders.length);
      itRange.setValues(itemsRows);

      // Định dạng dòng tiêu đề
      const headerRange2 = sheetItems.getRange(1, 1, 1, itemsHeaders.length);
      headerRange2.setBackground('#f1f5f9')
                  .setFontColor('#0f172a')
                  .setFontWeight('bold')
                  .setHorizontalAlignment('center')
                  .setVerticalAlignment('middle');

      sheetItems.setRowHeight(1, 35);
      sheetItems.setFrozenRows(1);

      const itemsRowCount = itemsRows.length - 1;
      if (itemsRowCount > 0) {
        sheetItems.getRange(2, 1, itemsRowCount, 1).setHorizontalAlignment('center');
        sheetItems.getRange(2, 2, itemsRowCount, 3).setHorizontalAlignment('center');
        sheetItems.getRange(2, 7, itemsRowCount, 1).setHorizontalAlignment('center'); // ĐVT
        sheetItems.getRange(2, 11, itemsRowCount, 1).setHorizontalAlignment('center'); // Thuế suất

        // Định dạng số lượng (#,##0.00)
        sheetItems.getRange(2, 8, itemsRowCount, 1)
                  .setNumberFormat('#,##0.00')
                  .setHorizontalAlignment('right');

        // Định dạng tiền tệ: Đơn giá (9), Thành tiền (10), Tiền thuế (12)
        sheetItems.getRange(2, 9, itemsRowCount, 2)
                  .setNumberFormat('#,##0')
                  .setHorizontalAlignment('right');
        sheetItems.getRange(2, 12, itemsRowCount, 1)
                  .setNumberFormat('#,##0')
                  .setHorizontalAlignment('right');

        // Dòng tổng cộng
        if (itemsData.length > 0) {
          const summaryRowIndex2 = itemsRows.length;
          const summaryRange2 = sheetItems.getRange(summaryRowIndex2, 1, 1, itemsHeaders.length);
          summaryRange2.setBackground('#f8fafc')
                      .setFontWeight('bold')
                      .setBorder(true, null, true, null, null, null, '#94a3b8', SpreadsheetApp.BorderStyle.SOLID_MEDIUM);
        }
      }

      sheetItems.autoResizeColumns(1, itemsHeaders.length);
      sheetItems.setColumnWidth(5, Math.max(sheetItems.getColumnWidth(5), 220)); // Tên bán
      sheetItems.setColumnWidth(6, Math.max(sheetItems.getColumnWidth(6), 280)); // Tên hàng hóa
    }

    // Đặt Sheet Bang_Ke_Tong_Hop làm active sheet
    ss.setActiveSheet(sheetInvoices);

    return {
      success: true,
      countInvoices: invoicesData.length,
      countItems: itemsData.length,
      spreadsheetUrl: ss.getUrl()
    };

  } catch (err) {
    Logger.log('Lỗi syncDataToSpreadsheet: ' + err.message);
    throw new Error('Lỗi ghi dữ liệu vào Google Sheet: ' + err.message);
  }
}

/**
 * Làm sạch dữ liệu trong 2 sheet bảng kê
 */
function clearSheetsData() {
  const ss = SpreadsheetApp.getActiveSpreadsheet();
  if (!ss) return;
  const s1 = ss.getSheetByName('Bang_Ke_Tong_Hop');
  const s2 = ss.getSheetByName('Chi_Tiet_Hang_Hoa');
  if (s1) s1.clear();
  if (s2) s2.clear();
  SpreadsheetApp.getUi().alert('Đã làm sạch dữ liệu 2 Sheet Bảng Kê Tổng Hợp và Chi Tiết Hàng Hóa.');
}

/**
 * ============================================================================
 * QUẢN LÝ CẤU HÌNH MẪU (PRESETS / MAPPING PROFILES)
 * Lưu trữ tại PropertiesService.getUserProperties()
 * ============================================================================
 */
const PRESETS_PROPERTY_KEY = 'XML_INVOICE_MAPPING_PRESETS';

/**
 * Lấy danh sách cấu hình mẫu đã lưu của người dùng
 */
function getPresetsFromStorage() {
  try {
    const userProperties = PropertiesService.getUserProperties();
    const data = userProperties.getProperty(PRESETS_PROPERTY_KEY);
    if (!data) return getDefaultPresets();
    return JSON.parse(data);
  } catch (e) {
    Logger.log('Lỗi đọc presets: ' + e.message);
    return getDefaultPresets();
  }
}

/**
 * Lưu cấu hình mẫu mới hoặc cập nhật
 */
function savePresetToStorage(name, mappingConfig) {
  try {
    const userProperties = PropertiesService.getUserProperties();
    let presets = getPresetsFromStorage();
    const parsedConfig = (typeof mappingConfig === 'string') ? JSON.parse(mappingConfig) : mappingConfig;
    presets[name] = parsedConfig;
    userProperties.setProperty(PRESETS_PROPERTY_KEY, JSON.stringify(presets));
    return { success: true, message: `Đã lưu mẫu "${name}" thành công!` };
  } catch (e) {
    Logger.log('Lỗi lưu preset: ' + e.message);
    throw new Error('Lỗi lưu preset: ' + e.message);
  }
}

/**
 * Xóa một cấu hình mẫu
 */
function deletePresetFromStorage(name) {
  try {
    const userProperties = PropertiesService.getUserProperties();
    let presets = getPresetsFromStorage();
    if (presets[name]) {
      delete presets[name];
      userProperties.setProperty(PRESETS_PROPERTY_KEY, JSON.stringify(presets));
      return { success: true, message: `Đã xóa mẫu "${name}" thành công!` };
    }
    return { success: false, message: 'Không tìm thấy mẫu cần xóa.' };
  } catch (e) {
    throw new Error('Lỗi xóa preset: ' + e.message);
  }
}

/**
 * Các cấu hình mẫu tích hợp sẵn
 */
function getDefaultPresets() {
  return {
    'preset_sapo': {
      name: 'Mẫu Sapo (Tự Tạo Mã SKU & Giá Bán Lẻ +15%)',
      columns: [
        { headerName: 'Mã sản phẩm (*)', type: 'formula', value: '{KyHieu} + "_" + {SoHD} + "_" + {STT}' },
        { headerName: 'Tên sản phẩm (*)', type: 'xml', value: 'item_name' },
        { headerName: 'Đơn vị tính', type: 'xml', value: 'item_unit' },
        { headerName: 'Số lượng', type: 'xml', value: 'item_qty' },
        { headerName: 'Giá nhập', type: 'xml', value: 'item_price' },
        { headerName: 'Giá bán lẻ (+15%)', type: 'formula', value: 'ROUND({DonGia} * 1.15, 0)' },
        { headerName: 'Tổng tiền có VAT', type: 'formula', value: '{ThanhTien} + {TienThue}' }
      ]
    },
    'preset_kiotviet': {
      name: 'Mẫu KiotViet (Nhập Hàng Ghép Tên & Barcode)',
      columns: [
        { headerName: 'Mã vạch / Barcode', type: 'formula', value: '{MSTBan} + {SoHD}' },
        { headerName: 'Tên Hàng Hóa', type: 'formula', value: '{TenHang} + " (" + {DVT} + ")"' },
        { headerName: 'Số lượng', type: 'xml', value: 'item_qty' },
        { headerName: 'Đơn giá nhập', type: 'xml', value: 'item_price' },
        { headerName: 'Thành tiền', type: 'xml', value: 'item_amount' },
        { headerName: 'Ghi chú', type: 'static', value: 'HĐĐT' }
      ]
    },
    'preset_misa': {
      name: 'Mẫu MISA (Nhập Kho & Hạch Toán)',
      columns: [
        { headerName: 'Diễn giải', type: 'formula', value: '"Nhập hàng HĐ " + {SoHD} + " - " + {TenBan}' },
        { headerName: 'Mã hàng', type: 'formula', value: '"VT_" + {STT}' },
        { headerName: 'Tên hàng', type: 'xml', value: 'item_name' },
        { headerName: 'ĐVT', type: 'xml', value: 'item_unit' },
        { headerName: 'Số lượng', type: 'xml', value: 'item_qty' },
        { headerName: 'Đơn giá', type: 'xml', value: 'item_price' },
        { headerName: 'Tiền hàng', type: 'xml', value: 'item_amount' },
        { headerName: 'Thuế GTGT', type: 'xml', value: 'item_taxAmount' },
        { headerName: 'Tổng thanh toán', type: 'formula', value: '{ThanhTien} + {TienThue}' }
      ]
    },
    'preset_thue': {
      name: 'Mẫu Bảng Kê Chi Tiết Thuế GTGT',
      columns: [
        { headerName: 'STT', type: 'formula', value: '{STT}' },
        { headerName: 'Số Hóa Đơn', type: 'xml', value: 'inv_number' },
        { headerName: 'Ký Hiệu', type: 'xml', value: 'inv_series' },
        { headerName: 'Ngày Lập', type: 'xml', value: 'inv_date' },
        { headerName: 'Tên Người Bán', type: 'xml', value: 'seller_name' },
        { headerName: 'MST Người Bán', type: 'xml', value: 'seller_tax' },
        { headerName: 'Mặt Hàng', type: 'xml', value: 'item_name' },
        { headerName: 'Doanh Số Chưa Thuế', type: 'xml', value: 'item_amount' },
        { headerName: 'Thuế Suất', type: 'xml', value: 'item_taxRate' },
        { headerName: 'Tiền Thuế GTGT', type: 'xml', value: 'item_taxAmount' },
        { headerName: 'Tổng Thanh Toán', type: 'formula', value: '{ThanhTien} + {TienThue}' }
      ]
    }
  };
}
