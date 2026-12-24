FROM node:22-alpine
WORKDIR /app
RUN npm install --global pnpm@10.15.0
COPY package.json pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile --prod
COPY src ./src
COPY public ./public
COPY LICENSE.md ./
RUN mkdir /data && chown node /data
USER node
ENV HOST=0.0.0.0 DB_PATH=/data/mergefloor.db
VOLUME /data
EXPOSE 4870
CMD ["node", "--disable-warning=ExperimentalWarning", "src/server.ts"]
