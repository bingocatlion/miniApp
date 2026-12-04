const local = {
  system: {
    updateTitle: 'システム更新のお知らせ',
    updateContent: '新しいバージョンが利用できます。今すぐページを更新しますか？',
    updateConfirm: '今すぐ更新',
    updateCancel: '後で'
  },
  common: {
    permissionRequired: 'この操作を行う権限がありません。',
    permissionRequiredRole: '必要なロール：{required}（現在：{current}）',
    noPermissionRole: 'ロールなし',
    action: '操作',
    add: '追加',
    addSuccess: '追加しました',
    backToHome: 'ホームに戻る',
    batchDelete: '一括削除',
    cancel: 'キャンセル',
    close: '閉じる',
    check: '確認する',
    selectAll: 'すべて選択',
    expandColumn: '列を展開',
    columnSetting: '列の設定',
    config: '設定',
    confirm: '確定',
    delete: '削除',
    deleteSuccess: '削除しました',
    confirmDelete: '削除してよろしいですか？',
    edit: '編集',
    warning: '警告',
    error: 'エラー',
    index: '番号',
    keywordSearch: 'キーワードを入力',
    logout: 'ログアウト',
    logoutConfirm: 'ログアウトしますか？',
    lookForward: '近日公開',
    modify: '変更',
    modifySuccess: '変更しました',
    noData: 'データがありません',
    operate: '操作する',
    pleaseCheckValue: '入力値を確認してください',
    refresh: '再読み込み',
    reset: 'リセット',
    search: '検索',
    switch: '切り替え',
    tip: 'ヒント',
    trigger: '実行',
    update: '更新',
    updateSuccess: '更新しました',
    userCenter: 'アカウント',
    yesOrNo: {
      yes: 'はい',
      no: 'いいえ'
    }
  },
  request: {
    logout: 'リクエスト失敗時にログアウトする',
    logoutMsg: 'セッションが無効です。再度ログインしてください。',
    logoutWithModal: 'リクエスト失敗時に通知してログアウトする',
    logoutWithModalMsg: 'セッションが無効です。再度ログインしてください。',
    refreshToken: 'トークンの有効期限が切れたため更新します',
    tokenExpired: 'トークンの有効期限が切れました'
  },
  theme: {
    themeDrawerTitle: 'テーマ設定',
    tabs: {
      appearance: '外観',
      layout: 'レイアウト',
      general: '一般',
      preset: 'プリセット'
    },
    appearance: {
      themeSchema: {
        title: 'カラーモード',
        light: 'ライト',
        dark: 'ダーク',
        auto: 'システムに合わせる'
      },
      grayscale: 'グレースケール',
      colourWeakness: '色覚サポート',
      themeColor: {
        title: 'テーマカラー',
        primary: 'メイン',
        info: '情報',
        success: '成功',
        warning: '警告',
        error: 'エラー',
        followPrimary: 'メインカラーに合わせる'
      },
      themeRadius: {
        title: '角の丸み'
      },
      recommendColor: '推奨カラーを適用',
      recommendColorDesc: '推奨カラーの計算方法',
      preset: {
        title: 'テーマプリセット',
        apply: '適用',
        applySuccess: 'プリセットを適用しました',
        default: {
          name: '既定のプリセット',
          desc: '標準設定のテーマ'
        },
        dark: {
          name: 'ダークプリセット',
          desc: '暗い環境向けのテーマ'
        },
        compact: {
          name: 'コンパクトプリセット',
          desc: '小さい画面向けのテーマ'
        },
        azir: {
          name: 'Azir プリセット',
          desc: '落ち着いた色合いのテーマ'
        }
      }
    },
    layout: {
      layoutMode: {
        title: 'レイアウトモード',
        vertical: '縦型',
        horizontal: '横型',
        'vertical-mix': '縦型ミックス',
        'vertical-hybrid-header-first': '左メニュー優先のハイブリッド',
        'top-hybrid-sidebar-first': 'サイドバー優先のハイブリッド',
        'top-hybrid-header-first': 'ヘッダー優先のハイブリッド',
        vertical_detail: '左側にメニュー、右側にコンテンツを表示します。',
        'vertical-mix_detail': 'メインメニューとサブメニューを左側に並べます。',
        'vertical-hybrid-header-first_detail': '上部にメインメニュー、左側に第 2・第 3 階層のメニューを表示します。',
        horizontal_detail: '上部にメニュー、下にコンテンツを表示します。',
        'top-hybrid-sidebar-first_detail': '左側にメインメニュー、上部にサブメニューを表示します。',
        'top-hybrid-header-first_detail': '上部にメインメニュー、左側にサブメニューを表示します。'
      },
      tab: {
        title: 'タブの設定',
        visible: 'タブを表示',
        cache: 'タブを保持',
        cacheTip: 'ページを離れてもタブの情報を保持します',
        height: 'タブバーの高さ',
        mode: {
          title: 'タブのスタイル',
          slider: 'スライダー',
          chrome: 'Chrome 風',
          button: 'ボタン'
        },
        closeByMiddleClick: '中クリックで閉じる',
        closeByMiddleClickTip: 'マウスの中ボタンでタブを閉じます'
      },
      header: {
        title: 'ヘッダー設定',
        height: 'ヘッダーの高さ',
        breadcrumb: {
          visible: 'パンくずリストを表示',
          showIcon: 'パンくずリストのアイコンを表示'
        }
      },
      sider: {
        title: 'サイドバー設定',
        inverted: '暗いサイドバー',
        width: 'サイドバーの幅',
        collapsedWidth: '折りたたみ時の幅',
        mixWidth: 'ミックスサイドバーの幅',
        mixCollapsedWidth: 'ミックスの折りたたみ時の幅',
        mixChildMenuWidth: 'サブメニューの幅',
        autoSelectFirstMenu: '最初のサブメニューを選択',
        autoSelectFirstMenuTip: '第 1 階層を選ぶと最初のサブメニューの末端ページを開きます'
      },
      footer: {
        title: 'フッター設定',
        visible: 'フッターを表示',
        fixed: 'フッターを固定',
        height: 'フッターの高さ',
        right: 'フッターを右側に表示'
      },
      content: {
        title: 'コンテンツ領域の設定',
        scrollMode: {
          title: 'スクロール範囲',
          tip: 'コンテンツのみ、またはヘッダーとフッターを含むページ全体をスクロールします',
          wrapper: 'ページ全体',
          content: 'コンテンツ'
        },
        page: {
          animate: 'ページ切り替えアニメーション',
          mode: {
            title: 'アニメーション効果',
            fade: 'フェード',
            'fade-slide': 'フェードとスライド',
            'fade-bottom': '下からフェード',
            'fade-scale': '拡大しながらフェード',
            'zoom-fade': '縮小しながらフェード',
            'zoom-out': '縮小',
            none: 'なし'
          }
        },
        fixedHeaderAndTab: 'ヘッダーとタブを固定'
      }
    },
    general: {
      title: '一般設定',
      watermark: {
        title: '透かしの設定',
        visible: '透かしを全画面に表示',
        text: '透かしのテキスト',
        enableUserName: 'ユーザー名を透かしに表示',
        enableTime: '現在時刻を表示',
        timeFormat: '時刻形式'
      },
      multilingual: {
        title: '言語設定',
        visible: '言語切り替えボタンを表示'
      },
      globalSearch: {
        title: '全体検索の設定',
        visible: '全体検索ボタンを表示'
      }
    },
    configOperation: {
      copyConfig: '設定をコピー',
      copySuccessMsg: 'コピーしました。src/theme/settings.ts の themeSettings を置き換えてください。',
      resetConfig: '設定をリセット',
      resetSuccessMsg: 'リセットしました'
    }
  },
  page: {
    branding: { unbound: 'このドメインはテナントに紐付けられていません', unavailable: 'テナントのブランド設定を読み込めなかったため、標準の外観を表示しています。', sso: 'エンタープライズシングルサインオン' },
    login: {
      common: {
        signIn: 'ログイン',
        loginOrRegister: 'ログイン・登録',
        userNamePlaceholder: 'ユーザー名を入力',
        phonePlaceholder: '電話番号を入力',
        codePlaceholder: '確認コードを入力',
        passwordPlaceholder: 'パスワードを入力',
        confirmPasswordPlaceholder: '確認のためパスワードを再入力',
        codeLogin: '確認コードでログイン',
        confirm: '確定',
        back: '戻る',
        validateSuccess: '確認が完了しました',
        loginSuccess: 'ログインしました',
        welcomeBack: 'お帰りなさい、{userName} さん'
      },
      pwdLogin: {
        authFailed: 'ログインできませんでした。ユーザー名とパスワードを確認してください。',
        title: 'パスワードでログイン',
        rememberMe: 'ログイン情報を保持',
        forgetPassword: 'パスワードをお忘れですか？',
        register: '登録',
        otherAccountLogin: '別のアカウントでログイン',
        otherLoginMode: '別の方法でログイン',
        superAdmin: 'スーパー管理者',
        admin: '管理者',
        user: 'ユーザー'
      },
      mfa: {
        challengeTitle: '2 段階認証',
        enrollmentTitle: '2 段階認証を設定',
        code: '認証アプリの 6 桁のコード',
        recoveryCode: 'リカバリーコード',
        useAuthenticator: '認証アプリを使う',
        useRecovery: 'リカバリーコードを使う',
        verify: '確認する',
        verifyFailed: '認証できませんでした。再試行するか、ログイン画面に戻ってください。',
        scan: '認証アプリでこの QR コードを読み取ってください。',
        qrCode: '認証アプリ設定用 QR コード',
        recoveryCodes: 'リカバリーコード',
        saveRecovery: '今すぐ保存してください。各コードは 1 回だけ使用できます。',
        newSetup: '設定を作り直す'
      },
      codeLogin: {
        title: '確認コードでログイン',
        getCode: '確認コードを取得',
        reGetCode: '{time} 秒後に再取得できます',
        sendCodeSuccess: '確認コードを送信しました',
        imageCodePlaceholder: '画像の確認コードを入力'
      },
      register: {
        title: '登録',
        email: 'メールアドレス',
        displayName: '表示名',
        password: 'パスワード',
        agreement: '次の内容を読み、同意します',
        protocol: '利用規約',
        policy: 'プライバシーポリシー'
      },
      verifyEmail: {
        waiting: 'メールを確認し、認証リンクを開いてください。',
        loading: 'メールアドレスを確認しています…',
        success: 'メールアドレスを確認しました。'
      },
      resetPwd: {
        title: 'パスワードを再設定'
      },
      bindWeChat: {
        title: 'WeChat を連携'
      }
    },
    home: {
      branchDesc: '開発とマージを容易にするため、メインブランチにはホームメニューを残し、その他の機能はサンプルブランチで管理しています。プレビューではサンプルブランチを表示します。',
      greeting: 'おはようございます、{userName} さん。',
      weatherDesc: '今日は曇りのち晴れ、気温は 20〜25℃です。',
      projectCount: 'プロジェクト数',
      todo: 'やること',
      message: 'メッセージ',
      downloadCount: 'ダウンロード数',
      registerCount: '登録数',
      schedule: '生活スケジュール',
      study: '学習',
      work: '仕事',
      rest: '休息',
      entertainment: '余暇',
      visitCount: 'アクセス数',
      turnover: '売上',
      dealCount: '取引件数',
      projectNews: {
        title: 'プロジェクトニュース',
        moreNews: 'その他のニュース',
        desc1: '2021 年 5 月 28 日、Soybean がオープンソースプロジェクト soybean-admin を作成しました。',
        desc2: 'Yanbowe がマルチタブバーの表示に関する問題を報告しました。',
        desc3: 'Soybean が soybean-admin のリリース準備を始めました。',
        desc4: 'Soybean はプロジェクトのドキュメントを執筆しています。',
        desc5: 'Soybean がワークスペースのサンプルページを作成しました。'
      },
      creativity: '創造性'
    }
  },
  form: {
    required: '入力が必要です',
    userName: {
      required: 'ユーザー名を入力',
      invalid: 'ユーザー名の形式が正しくありません'
    },
    phone: {
      required: '電話番号を入力',
      invalid: '電話番号の形式が正しくありません'
    },
    pwd: {
      required: 'パスワードを入力',
      invalid: '英数字とアンダースコアを含む 6〜18 文字で入力してください'
    },
    confirmPwd: {
      required: '確認のためパスワードを再入力',
      invalid: 'パスワードが一致しません'
    },
    code: {
      required: '確認コードを入力',
      invalid: '確認コードの形式が正しくありません'
    },
    email: {
      required: 'メールアドレスを入力',
      invalid: 'メールアドレスの形式が正しくありません'
    }
  },
  dropdown: {
    closeCurrent: 'このタブを閉じる',
    closeOther: '他のタブを閉じる',
    closeLeft: '左側のタブを閉じる',
    closeRight: '右側のタブを閉じる',
    closeAll: 'すべてのタブを閉じる',
    pin: 'タブを固定',
    unpin: 'タブの固定を解除'
  },
  icon: {
    themeConfig: 'テーマ設定',
    themeSchema: 'カラーモード',
    lang: '言語を切り替える',
    fullscreen: '全画面表示',
    fullscreenExit: '全画面表示を終了',
    reload: 'ページを再読み込み',
    collapse: 'メニューを折りたたむ',
    expand: 'メニューを展開する',
    pin: '固定',
    unpin: '固定を解除'
  },
  datatable: {
    itemCount: '全 {total} 件',
    fixed: {
      left: '左に固定',
      right: '右に固定',
      unFixed: '固定を解除'
    }
  }
};

export default local;
