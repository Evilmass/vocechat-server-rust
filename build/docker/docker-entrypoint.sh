#!/bin/sh

#uid=${UID:=$(id -u)}
#gid=${GID:=$(id -g)}
#admin_user=${ADMIN_USER:="admin"}
#admin_password=${ADMIN_PASSWORD:="123456"}
#domain=${DOMAIN:=""}
#
#if test ! -z $domain; then
#  sed -i "s/# domain = .*\$/domain = \"$domain\"/ig" /home/vocechat-server/config/config.toml
#fi
#
#if grep -q "name = \"$admin_user\"" /home/vocechat-server/config/config.toml; then
#cat <<EOT >> /home/vocechat-server/config/config.toml
#[[user]]
#name = "$admin_user"
#password = "$admin_password"
#email = "$admin_user@$domain"
#is_admin = true
#EOT
#fi

cd /home/vocechat-server/
if test $# -eq 0; then
  echo "./vocechat-server"
  exec ./vocechat-server
fi
case "$1" in
    *.toml|--*)
      echo "./vocechat-server $*"
      exec ./vocechat-server "$@"
      ;;
    *)
      echo "$*"
      exec "$@"
      ;;
esac
