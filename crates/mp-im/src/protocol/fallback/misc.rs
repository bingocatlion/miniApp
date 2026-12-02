//! Miscellaneous compatibility candidates in historical registration order.

use im_protocol::protocol::ApiMethodId;

/// Miscellaneous method IDs and their original fixed-error labels.
pub(super) const METHODS: &[(ApiMethodId, &str)] = &[
    (
        ApiMethodId::ApiAccountCancelpasswordemail,
        "ApiAccountCancelpasswordemail",
    ),
    (
        ApiMethodId::ApiAccountChangeauthorizationsettings,
        "ApiAccountChangeauthorizationsettings",
    ),
    (
        ApiMethodId::ApiAccountDeclinepasswordreset,
        "ApiAccountDeclinepasswordreset",
    ),
    (
        ApiMethodId::ApiAccountGetnotifyexceptions,
        "ApiAccountGetnotifyexceptions",
    ),
    (
        ApiMethodId::ApiAccountInvalidatesignincodes,
        "ApiAccountInvalidatesignincodes",
    ),
    (
        ApiMethodId::ApiAccountRegisterdevice,
        "ApiAccountRegisterdevice",
    ),
    (
        ApiMethodId::ApiAccountResetpassword,
        "ApiAccountResetpassword",
    ),
    (
        ApiMethodId::ApiAccountUnregisterdevice,
        "ApiAccountUnregisterdevice",
    ),
    (ApiMethodId::ApiChatCreate, "ApiChatCreate"),
    (ApiMethodId::ApiChatDelete, "ApiChatDelete"),
    (ApiMethodId::ApiChatUpdateSettings, "ApiChatUpdateSettings"),
    (
        ApiMethodId::ApiChatlistsCheckchatlistinvite,
        "ApiChatlistsCheckchatlistinvite",
    ),
    (
        ApiMethodId::ApiChatlistsDeleteexportedinvite,
        "ApiChatlistsDeleteexportedinvite",
    ),
    (
        ApiMethodId::ApiChatlistsEditexportedinvite,
        "ApiChatlistsEditexportedinvite",
    ),
    (
        ApiMethodId::ApiChatlistsExportchatlistinvite,
        "ApiChatlistsExportchatlistinvite",
    ),
    (
        ApiMethodId::ApiChatlistsGetchatlistupdates,
        "ApiChatlistsGetchatlistupdates",
    ),
    (
        ApiMethodId::ApiChatlistsGetexportedinvites,
        "ApiChatlistsGetexportedinvites",
    ),
    (
        ApiMethodId::ApiChatlistsGetleavechatlistsuggestions,
        "ApiChatlistsGetleavechatlistsuggestions",
    ),
    (
        ApiMethodId::ApiChatlistsHidechatlistupdates,
        "ApiChatlistsHidechatlistupdates",
    ),
    (
        ApiMethodId::ApiChatlistsJoinchatlistinvite,
        "ApiChatlistsJoinchatlistinvite",
    ),
    (
        ApiMethodId::ApiChatlistsJoinchatlistupdates,
        "ApiChatlistsJoinchatlistupdates",
    ),
    (
        ApiMethodId::ApiChatlistsLeavechatlist,
        "ApiChatlistsLeavechatlist",
    ),
    (
        ApiMethodId::ApiHelpAccepttermsofservice,
        "ApiHelpAccepttermsofservice",
    ),
    (
        ApiMethodId::ApiHelpDismisssuggestion,
        "ApiHelpDismisssuggestion",
    ),
    (ApiMethodId::ApiHelpEdituserinfo, "ApiHelpEdituserinfo"),
    (ApiMethodId::ApiHelpGetconfig, "ApiHelpGetconfig"),
    (ApiMethodId::ApiHelpGetappconfig, "ApiHelpGetappconfig"),
    (ApiMethodId::ApiHelpGetappupdate, "ApiHelpGetappupdate"),
    (
        ApiMethodId::ApiHelpGetdeeplinkinfo,
        "ApiHelpGetdeeplinkinfo",
    ),
    (
        ApiMethodId::ApiHelpGetcountrieslist,
        "ApiHelpGetcountrieslist",
    ),
    (ApiMethodId::ApiHelpGetcdnconfig, "ApiHelpGetcdnconfig"),
    (ApiMethodId::ApiHelpGetinvitetext, "ApiHelpGetinvitetext"),
    (ApiMethodId::ApiHelpGetnearestdc, "ApiHelpGetnearestdc"),
    (
        ApiMethodId::ApiHelpGetpassportconfig,
        "ApiHelpGetpassportconfig",
    ),
    (ApiMethodId::ApiHelpGetpeercolors, "ApiHelpGetpeercolors"),
    (
        ApiMethodId::ApiHelpGetpeerprofilecolors,
        "ApiHelpGetpeerprofilecolors",
    ),
    (
        ApiMethodId::ApiHelpGetpremiumpromo,
        "ApiHelpGetpremiumpromo",
    ),
    (ApiMethodId::ApiHelpGetpromodata, "ApiHelpGetpromodata"),
    (
        ApiMethodId::ApiHelpGetrecentmeurls,
        "ApiHelpGetrecentmeurls",
    ),
    (ApiMethodId::ApiHelpGetsupport, "ApiHelpGetsupport"),
    (ApiMethodId::ApiHelpGetsupportname, "ApiHelpGetsupportname"),
    (
        ApiMethodId::ApiHelpGettermsofserviceupdate,
        "ApiHelpGettermsofserviceupdate",
    ),
    (
        ApiMethodId::ApiHelpGettimezoneslist,
        "ApiHelpGettimezoneslist",
    ),
    (ApiMethodId::ApiHelpGetdcoptions, "ApiHelpGetdcoptions"),
    (ApiMethodId::ApiHelpHidepromodata, "ApiHelpHidepromodata"),
    (ApiMethodId::ApiHelpSaveapplog, "ApiHelpSaveapplog"),
    (
        ApiMethodId::ApiHelpSetbotupdatesstatus,
        "ApiHelpSetbotupdatesstatus",
    ),
    (
        ApiMethodId::ApiLangpackGetlangpack,
        "ApiLangpackGetlangpack",
    ),
    (ApiMethodId::ApiLangpackGetstrings, "ApiLangpackGetstrings"),
    (
        ApiMethodId::ApiLangpackGetdifference,
        "ApiLangpackGetdifference",
    ),
    (
        ApiMethodId::ApiLangpackGetlanguages,
        "ApiLangpackGetlanguages",
    ),
    (
        ApiMethodId::ApiLangpackGetlanguage,
        "ApiLangpackGetlanguage",
    ),
    (ApiMethodId::ApiChatGetList, "ApiChatGetList"),
    (ApiMethodId::ApiAccountReportpeer, "ApiAccountReportpeer"),
    (
        ApiMethodId::ApiAccountReportprofilephoto,
        "ApiAccountReportprofilephoto",
    ),
    (ApiMethodId::ApiHelpGetuserinfo, "ApiHelpGetuserinfo"),
];
