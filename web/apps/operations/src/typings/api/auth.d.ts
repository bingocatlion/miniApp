declare namespace Api {
  /**
   * namespace Auth
   *
   * backend api module: "auth"
   */
  namespace Auth {
    interface UserInfo {
      userId: string;
      userName: string;
      roles: string[];
      buttons: string[];
      homePath: string;
      locale: string;
      orgs: import('@mp/console-sdk-adapter').ConsoleProfile['orgs'];
    }
  }
}
